#!/usr/bin/env python3
"""Exercise the exact credential-bearing inline scripts against mocked GitHub APIs."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
import yaml

ROOT = Path(__file__).resolve().parents[2]
SHA = 'a' * 40
WORKFLOW = '.github/workflows/candidate-gui.yml'
REF = f'bearyjd/snitchwatch/{WORKFLOW}@refs/heads/r18-candidate'


def encode(value):
    return (json.dumps(value, sort_keys=True, separators=(',', ':')) + '\n').encode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


HARNESS = r'''
const fs = require('fs');
const spec = JSON.parse(fs.readFileSync(process.argv[2]));
const calls = [];
const missing = () => { const error = new Error('missing'); error.status = 404; throw error; };
const repo = {owner: 'bearyjd', repo: 'snitchwatch'};
const context = {repo, eventName: 'push', ref: 'refs/heads/r18-candidate', ...spec.context};
// Answer only for the names and ids this workflow may use. Any other request throws without a
// 404 status, so it can't pass for "not there yet", and is recorded: exercise() fails the test,
// so the mock's own error can't pass for the workflow refusing.
const unexpected = [];
const only = (args, expected) => {
  for (const [key, value] of Object.entries({owner: 'bearyjd', repo: 'snitchwatch', ...expected}))
    if (args[key] !== value) {
      unexpected.push(`${key}=${args[key]}`);
      throw new Error(`unexpected API request: ${key}=${args[key]}`);
    }
};
const sha = process.env.GITHUB_SHA;
const RELEASE_ID = 7;
const core = {exportVariable: (key, value) => {process.env[key] = value;}, info: () => {}};
const github = {rest: {
  repos: {
    getContent: async args => {
      const known = args.path === 'vendor/opensnitch' || Object.hasOwn(spec.source, args.path);
      only(args, {ref: sha, path: known ? args.path : 'a fixture path'});
      if(args.path === 'vendor/opensnitch') return {data: {sha: spec.submodule}};
      const bytes = Buffer.from(spec.source[args.path], 'base64');
      return {data: {type: 'file', encoding: 'base64', size: bytes.length, content: bytes.toString('base64')}};
    },
    getReleaseByTag: async args => {only(args, {tag: 'r18-candidate'}); return spec.releaseExists ? {data: {id: 1}} : missing();},
    createRelease: async args => {only(args, {tag_name: 'r18-candidate'}); calls.push(['create', args]); return {data: {id: RELEASE_ID, html_url: 'candidate-url'}};},
    uploadReleaseAsset: async args => {only(args, {release_id: RELEASE_ID}); const sha256 = require('crypto').createHash('sha256').update(args.data).digest('hex'); calls.push(['upload', {name: args.name, sha256}]); if (spec.moveTagDuringUpload) spec.tag.sha = 'f'.repeat(40); return {data: {name: args.name, size: args.data.length, digest: spec.badUpload ? 'wrong' : 'sha256:' + sha256}};},
    updateRelease: async args => {only(args, {release_id: RELEASE_ID}); calls.push(['update', args]); return {data: {}};}
  },
  git: {
    getCommit: async args => {only(args, {commit_sha: sha}); return {data: {tree: {sha: spec.tree}}};},
    createRef: async args => {
      only(args, {ref: 'refs/tags/r18-candidate', sha});
      if (spec.createRefError) {const error = new Error('create ref failed'); error.status = spec.createRefError; throw error;}
      if (spec.tag) throw new Error('existing ref cannot be overwritten');
      calls.push(['tag', args]); spec.tag = spec.createdTag || {type: 'commit', sha: args.sha};
      return {data: {ref: args.ref, object: spec.tag}};
    },
    getRef: async args => {
      only(args, {});
      if (args.ref === 'heads/r18-candidate') return {data: {object: {sha: spec.branch}}};
      only(args, {ref: 'tags/r18-candidate'});
      if (spec.getRefError) {const error = new Error('get ref failed'); error.status = spec.getRefError; throw error;}
      return spec.tag ? {data: {object: spec.tag}} : missing();
    }
  },
  actions: {
    listWorkflowRuns: async args => {only(args, {workflow_id: 'ci.yml', head_sha: sha}); return {data: {workflow_runs: spec.runs}};},
    listJobsForWorkflowRun: async args => {
      // Only a finished run may be judged by its jobs.
      const run = spec.runs.find(run => run.id === args.run_id && run.status === 'completed');
      only(args, {filter: 'latest', run_id: run ? run.id : 'a completed run'});
      return {data: {jobs: spec.jobs}};
    }
  }
}};
(async () => {
  try {
    await new Function('github','context','core','require',`return (async () => {${spec.validate}})();`)(github, context, core, require);
    if (spec.tagAfterValidation) spec.tag = spec.tagAfterValidation;
    if (spec.getRefErrorAfterValidation) spec.getRefError = spec.getRefErrorAfterValidation;
    if (spec.afterValidation) {
      fs.appendFileSync(process.env.RUNNER_TEMP + '/candidate-data/' + spec.afterValidation, 'tamper');
    }
    await new Function('github','context','core','require',`return (async () => {${spec.publish}})();`)(github, context, core, require);
    console.log(JSON.stringify({ok:true, calls, unexpected}));
  } catch(error) {
    console.log(JSON.stringify({ok:false, error:error.message, calls, unexpected}));
  }
})();
'''


class Publication(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.workflow = yaml.safe_load((ROOT / WORKFLOW).read_text())
        scripts = [step['with']['script'] for step in cls.workflow['jobs']['publish']['steps']
                   if 'with' in step and 'script' in step['with']]
        cls.validate, cls.publish = scripts

    def fixture(self):
        manifest = (ROOT / 'packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml').read_bytes()
        lock = (ROOT / 'Cargo.lock').read_bytes()
        pin = json.loads((ROOT / 'packaging/flatpak/cargo-generator-pin.json').read_text())
        assets = {
            # Not valid UTF-8, like a real bundle: reading it as text would change it.
            'snitchwatch-system-r18.flatpak': b'bundle bytes never executed\x00\xff\x80\xfe',
            'build.log': b'clean build log', 'system-manifest.yml': manifest,
            'metadata.ini': b'[Environment]\nSNITCHWATCH_SYSTEM_BRIDGE=1\n',
            'resolved-manifest.json': b'{}\n', 'generated-cargo-sources.json': b'[]\n',
        }
        evidence = {'schema': 1, 'source_commit': SHA, 'source_tree': 'b' * 40,
                    'submodule_commit': 'c' * 40, 'workflow_sha': SHA, 'workflow_ref': REF,
                    'run_id': '22', 'run_attempt': '1', 'profile': 'system', 'workflow': WORKFLOW,
                    'workflow_sha256': digest((ROOT / WORKFLOW).read_bytes()),
                    'manifest_sha256': digest(manifest), 'cargo_lock_sha256': digest(lock),
                    'permissions_sha256': digest(assets['metadata.ini']), 'generator': pin,
                    'binary_path': '/app/bin/snitchwatch-kirigami', 'binary_sha256': 'd' * 64,
                    'flatpak_commit': 'e' * 64,
                    'flatpak_inputs': {ref: 'f' * 64 for ref in [
                        'runtime/org.kde.Platform/x86_64/6.11', 'runtime/org.kde.Sdk/x86_64/6.11',
                        'runtime/org.freedesktop.Sdk.Extension.rust-stable/x86_64/25.08']}}
        assets['generator-provenance.json'] = encode({'generator': pin,
            'cargo_lock_sha256': digest(lock), 'generated_sources_sha256': digest(assets['generated-cargo-sources.json'])})
        packet = {'schema': 1, 'repository': 'bearyjd/snitchwatch', 'target': 'r18-candidate',
                  'ref': 'refs/heads/r18-candidate', 'source_commit': SHA, 'workflow_sha': SHA,
                  'workflow_ref': REF, 'run_id': '22', 'run_attempt': '1', 'profile': 'system'}
        import base64
        spec = {'validate': self.validate, 'publish': self.publish, 'context': {},
                'tree': 'b' * 40, 'submodule': 'c' * 40, 'branch': SHA,
                'source': {WORKFLOW: base64.b64encode((ROOT / WORKFLOW).read_bytes()).decode(),
                           'Cargo.lock': base64.b64encode(lock).decode(),
                           'packaging/flatpak/org.snitchwatch.Snitchwatch.system.yml': base64.b64encode(manifest).decode(),
                           'packaging/flatpak/cargo-generator-pin.json': base64.b64encode(encode(pin)).decode()},
                'runs': [{'id': 12, 'head_sha': SHA, 'head_branch': 'r18-candidate', 'event': 'push',
                          'status': 'completed', 'conclusion': 'success', 'run_attempt': 1,
                          'repository': {'full_name': 'bearyjd/snitchwatch'}}],
                'jobs': [{'name': name, 'head_sha': SHA, 'run_attempt': 1, 'conclusion': 'success'}
                         for name in ['check', 'test', 'package-check', 'kirigami', 'candidate-contract']]}
        return assets, evidence, packet, spec

    def exercise(self, mutate=None, *, tamper=None, after=None, env_change=None, file_attack=None):
        assets, evidence, packet, spec = self.fixture()
        if mutate:
            mutate(assets, evidence, packet, spec)
        assets['provenance.json'] = encode(evidence)
        packet['assets'] = {name: {'sha256': digest(data), 'size': len(data)} for name, data in assets.items()}
        raw = encode(packet)
        if tamper == 'packet':
            raw += b' '
        assets['candidate-packet.json'] = raw
        if tamper and tamper != 'packet':
            assets[tamper] += b'tamper'
        with tempfile.TemporaryDirectory(prefix='candidate-publisher-test-') as temp:
            temp = Path(temp)
            data = temp / 'candidate-data'
            data.mkdir()
            for name, content in assets.items():
                (data / name).write_bytes(content)
            if file_attack == 'symlink':
                (data / 'build.log').unlink()
                (data / 'build.log').symlink_to(data / 'metadata.ini')
            elif file_attack == 'hardlink':
                (data / 'build.log').unlink()
                os.link(data / 'metadata.ini', data / 'build.log')
            elif file_attack == 'oversized':
                with (data / 'build.log').open('r+b') as file:
                    file.truncate(64 * 1024 * 1024 + 1)
            elif file_attack == 'empty':
                (data / 'build.log').write_bytes(b'')
            if after:
                spec['afterValidation'] = after
            env = os.environ.copy()
            env.update({'GITHUB_SHA': SHA, 'REVIEWED_SHA': SHA, 'GITHUB_WORKFLOW_SHA': SHA,
                        'GITHUB_WORKFLOW_REF': REF, 'GITHUB_RUN_ID': '22', 'GITHUB_RUN_ATTEMPT': '1',
                        'RUNNER_TEMP': str(temp), 'PACKET_SHA256': digest(encode(packet))})
            if env_change:
                env.update(env_change)
            fixture = temp / 'fixture.json'
            fixture.write_text(json.dumps(spec))
            harness = temp / 'harness.js'
            harness.write_text(HARNESS)
            result = subprocess.run(['node', str(harness), str(fixture)], env=env, text=True,
                                    capture_output=True, timeout=20, check=True)
            result = json.loads(result.stdout)
            self.assertEqual(result['unexpected'], [], 'the workflow asked for the wrong thing')
            result['packet_sha256'] = digest(raw)
            result['asset_sha256'] = {name: digest(content) for name, content in assets.items()}
            return result

    def refused(self, result):
        self.assertFalse(result['ok'], result)
        self.assertEqual(result['calls'], [], 'refusal must precede all release writes')

    def test_fixed_prerelease_success(self):
        result = self.exercise()
        self.assertTrue(result['ok'], result)
        # Whole arguments: an extra or changed field could retarget or promote the release.
        create = next(call[1] for call in result['calls'] if call[0] == 'create')
        self.assertEqual(create, {
            'owner': 'bearyjd', 'repo': 'snitchwatch', 'tag_name': 'r18-candidate',
            'target_commitish': SHA, 'name': 'r18 system GUI candidate',
            'prerelease': True, 'draft': True, 'make_latest': 'false',
            'body': 'Candidate only. Runtime acceptance pending.\n'
                    f'Source: {SHA}\nPacket SHA256: {result["packet_sha256"]}\nCI run: 12\n'
                    'Preserve these bundle bytes for any accepted promotion.'})
        self.assertEqual(result['calls'][-1], ['update', {
            'owner': 'bearyjd', 'repo': 'snitchwatch', 'release_id': 7,
            'draft': False, 'prerelease': True, 'make_latest': 'false'}])
        self.assertEqual(len(result['calls']), 12)

    def test_bundle_filename_contract(self):
        result = self.exercise()
        uploads = [call[1]['name'] for call in result['calls'] if call[0] == 'upload']
        self.assertCountEqual(uploads, [
            'snitchwatch-system-r18.flatpak', 'build.log', 'system-manifest.yml', 'metadata.ini',
            'resolved-manifest.json', 'generated-cargo-sources.json', 'generator-provenance.json',
            'provenance.json', 'candidate-packet.json'])
        self.assertIn('snitchwatch-system-r18.flatpak', uploads)
        self.assertNotIn('snitchwatch-system-r13-candidate.flatpak', uploads)
        self.assertNotIn('snitchwatch-system-r15.flatpak', uploads)
        self.assertNotIn('snitchwatch-system-r16.flatpak', uploads)
        self.assertNotIn('snitchwatch-system-r17.flatpak', uploads)

        for old_name in ['snitchwatch-system-r13-candidate.flatpak', 'snitchwatch-system-r15.flatpak',
                         'snitchwatch-system-r16.flatpak', 'snitchwatch-system-r17.flatpak']:
            def use_old_name(assets, evidence, packet, spec, old_name=old_name):
                assets[old_name] = assets.pop('snitchwatch-system-r18.flatpak')

            # exercise() recomputes the packet hashes: valid bytes under the old name
            # must still be refused before any publication writes.
            with self.subTest(bundle=old_name):
                self.refused(self.exercise(use_old_name))

    def test_each_upload_carries_its_own_file(self):
        # The workflow compares GitHub's digest with the bytes it sent, so it can't
        # notice sending one file's bytes under another file's name.
        result = self.exercise()
        self.assertTrue(result['ok'], result)
        uploads = {call[1]['name']: call[1]['sha256'] for call in result['calls'] if call[0] == 'upload'}
        self.assertEqual(uploads, result['asset_sha256'])
        self.assertEqual(len(set(uploads.values())), len(uploads), 'fixture files must differ')

    def test_prior_round_context_is_refused(self):
        for old in ['r13-candidate', 'r14-candidate', 'r15-candidate', 'r15.1-candidate', 'r16-candidate',
                    'r16.1-candidate', 'r16.2-candidate', 'r16.3-candidate',
                    'r17-candidate']:
            with self.subTest(round=old):
                self.refused(self.exercise(lambda a, e, p, s: s.update(
                    {'context': {'ref': f'refs/heads/{old}'}})))
                self.refused(self.exercise(lambda a, e, p, s: p.update(
                    {'target': old, 'ref': f'refs/heads/{old}'})))

    def test_missing_tag_created_before_draft(self):
        result = self.exercise()
        self.assertTrue(result['ok'], result)
        self.assertEqual(result['calls'][0], ['tag', {
            'owner': 'bearyjd', 'repo': 'snitchwatch',
            'ref': 'refs/tags/r18-candidate', 'sha': SHA}])
        self.assertEqual(result['calls'][1][0], 'create')
        self.assertEqual([call[0] for call in result['calls']].count('tag'), 1)

    def test_exact_existing_tag_is_preserved(self):
        result = self.exercise(lambda a, e, p, s: s.update(
            {'tag': {'type': 'commit', 'sha': SHA}}))
        self.assertTrue(result['ok'], result)
        self.assertNotIn('tag', [call[0] for call in result['calls']])
        self.assertEqual(result['calls'][0][0], 'create')

    def test_tag_api_failure_is_not_missing_or_overwritten(self):
        for key, status in [('getRefError', 403), ('getRefError', 500),
                            ('createRefError', 403), ('createRefError', 404), ('createRefError', 409),
                            ('createRefError', 422), ('createRefError', 500)]:
            with self.subTest(key=key, status=status):
                self.refused(self.exercise(lambda a, e, p, s: s.update({key: status})))

    def test_tag_changed_or_lookup_failed_after_validation(self):
        for change in [{'tagAfterValidation': {'type': 'commit', 'sha': 'f' * 40}},
                       {'tagAfterValidation': {'type': 'tag', 'sha': SHA}},
                       {'getRefErrorAfterValidation': 403}, {'getRefErrorAfterValidation': 500}]:
            with self.subTest(change=change):
                self.refused(self.exercise(lambda a, e, p, s: s.update(change)))

    def test_bad_created_tag_holds_before_draft(self):
        for tag in [{'type': 'commit', 'sha': 'f' * 40},
                    {'type': 'tag', 'sha': SHA}]:
            with self.subTest(tag=tag):
                result = self.exercise(lambda a, e, p, s: s.update({'createdTag': tag}))
                self.assertFalse(result['ok'], result)
                self.assertEqual([call[0] for call in result['calls']], ['tag'])

    def test_packet_identity_substitutions(self):
        for key, wrong in {'schema': 2, 'repository': 'attacker/snitchwatch', 'target': 'v13',
                           'ref': 'refs/heads/main', 'source_commit': 'f' * 40, 'workflow_sha': 'f' * 40,
                           'workflow_ref': REF.replace('r18-candidate', 'main'), 'run_id': '23',
                           'run_attempt': '2', 'profile': 'legacy'}.items():
            with self.subTest(key=key):
                self.refused(self.exercise(lambda a, e, p, s: p.update({key: wrong})))

    def test_provenance_substitutions(self):
        for key, wrong in {'source_commit': 'f' * 40, 'source_tree': 'f' * 40,
                           'submodule_commit': 'f' * 40, 'workflow_sha256': 'f' * 64,
                           'cargo_lock_sha256': 'f' * 64, 'manifest_sha256': 'f' * 64,
                           'permissions_sha256': 'f' * 64, 'profile': 'legacy',
                           'binary_path': '/app/bin/untrusted', 'binary_sha256': 'invalid'}.items():
            with self.subTest(key=key):
                self.refused(self.exercise(lambda a, e, p, s: e.update({key: wrong})))

    def test_hash_tampering(self):
        for name in ['packet', 'snitchwatch-system-r18.flatpak', 'system-manifest.yml',
                     'metadata.ini', 'generated-cargo-sources.json', 'provenance.json']:
            with self.subTest(name=name):
                self.refused(self.exercise(tamper=name))

    def test_after_validation_tampering(self):
        for name in ['candidate-packet.json', 'snitchwatch-system-r18.flatpak']:
            with self.subTest(name=name):
                self.refused(self.exercise(after=name))

    def test_ref_target_context(self):
        for change in [{'GITHUB_WORKFLOW_SHA': 'f' * 40}, {'REVIEWED_SHA': 'f' * 40},
                       {'GITHUB_WORKFLOW_REF': REF.replace('r18-candidate', 'main')},
                       {'PACKET_SHA256': 'f' * 64}]:
            with self.subTest(change=change):
                self.refused(self.exercise(env_change=change))
        for context in [{'eventName': 'workflow_dispatch'}, {'eventName': 'pull_request'}, {'eventName': 'schedule'}, {'ref': 'refs/heads/main'},
                        {'repo': {'owner': 'attacker', 'repo': 'snitchwatch'}}]:
            self.refused(self.exercise(lambda a, e, p, s: s.update({'context': context})))

    def test_missing_failed_stale_ci(self):
        variants = [lambda s: s.update({'runs': []}), lambda s: s['runs'][0].update({'conclusion': 'failure'}),
                    lambda s: s['runs'][0].update({'status': 'in_progress'}),
                    lambda s: s['runs'][0].update({'head_sha': 'f' * 40}),
                    lambda s: s.update({'jobs': s['jobs'][:-1]}),
                    lambda s: s['jobs'][0].update({'conclusion': 'skipped'}),
                    lambda s: s['jobs'][0].update({'run_attempt': 2})]
        for i, variant in enumerate(variants):
            with self.subTest(i=i):
                self.refused(self.exercise(lambda a, e, p, s: variant(s)))

    def test_newer_in_flight_ci_run_does_not_mask_completed_run(self):
        # listWorkflowRuns is newest-first. The candidate push starts its own newer
        # first-attempt ci.yml run on the same SHA; only that kind of unfinished run
        # is skipped. An unfinished rerun (attempt > 1 or unknown) is judged and holds.
        def runs(*newest_first):
            def build(i, branch, status, conclusion, attempt=1):
                run = {**self.fixture()[3]['runs'][0], 'id': 13 + len(newest_first) - i,
                       'head_branch': branch, 'status': status, 'conclusion': conclusion,
                       'run_attempt': attempt}
                if attempt is None:
                    del run['run_attempt']
                return run
            return lambda a, e, p, s: s.update({'runs': [
                build(i, *run) for i, run in enumerate(newest_first)]})
        in_flight = ('r18-candidate', 'in_progress', None)
        main_green = ('main', 'completed', 'success')
        for accepted in [(in_flight, main_green),
                         (('r18-candidate', 'queued', None), main_green),
                         (('', 'in_progress', None, 1), main_green)]:
            with self.subTest(accepted=accepted):
                result = self.exercise(runs(*accepted))
                self.assertTrue(result['ok'], result)
        for newest_first in [(('r18-candidate', 'completed', 'failure'), main_green),
                             (('r18-candidate', 'completed', 'cancelled'), main_green),
                             (in_flight, ('main', 'completed', 'failure')),
                             (in_flight, ('main', 'queued', None)),
                             # A failed/cancelled newer run that is re-run must not expose green A.
                             (('r18-candidate', 'in_progress', None, 2), main_green),
                             (('r18-candidate', 'queued', None, 2), main_green),
                             (in_flight, ('r18-candidate', 'in_progress', None, 3), main_green),
                             # Unknown attempt on an unfinished run fails closed.
                             (('r18-candidate', 'in_progress', None, None), main_green),
                             (('r18-candidate', 'in_progress', None, '1'), main_green)]:
            with self.subTest(runs=newest_first):
                self.refused(self.exercise(runs(*newest_first)))

    def test_branch_tag_release_refusals(self):
        for change in [{'branch': 'f' * 40}, {'tag': {'type': 'commit', 'sha': 'f' * 40}},
                       {'tag': {'type': 'tag', 'sha': SHA}}, {'releaseExists': True}]:
            with self.subTest(change=change):
                self.refused(self.exercise(lambda a, e, p, s: s.update(change)))

    def test_unknown_packet_path_runtime_generator(self):
        variants = [lambda a, e, p, s: p.update({'accepted': True}),
                    lambda a, e, p, s: a.update({'unexpected.sh': b'exit 0'}),
                    lambda a, e, p, s: e['flatpak_inputs'].update({'runtime/org.kde.Sdk/x86_64/6.11': 'bad'}),
                    lambda a, e, p, s: e['generator'].update({'sha256': 'f' * 64})]
        for i, variant in enumerate(variants):
            with self.subTest(i=i):
                self.refused(self.exercise(variant))

    def test_partial_upload_or_moved_tag_stays_draft(self):
        for change in [{'badUpload': True}, {'moveTagDuringUpload': True}]:
            with self.subTest(change=change):
                result = self.exercise(lambda a, e, p, s: s.update(change))
                self.assertFalse(result['ok'], result)
                create = next(call[1] for call in result['calls'] if call[0] == 'create')
                self.assertTrue(create['draft'])
                self.assertNotIn('update', [call[0] for call in result['calls']])

    def test_bounded_regular_files_only(self):
        for attack in ['symlink', 'hardlink', 'oversized', 'empty']:
            with self.subTest(attack=attack):
                self.refused(self.exercise(file_attack=attack))

    def test_round_trigger_and_artifact_identities(self):
        # PyYAML's YAML 1.1 loader treats the workflow key "on" as True.
        trigger = self.workflow.get('on', self.workflow.get(True))
        self.assertEqual(trigger['push']['branches'], ['r18-candidate'])
        ci = yaml.safe_load((ROOT / '.github/workflows/ci.yml').read_text())
        ci_trigger = ci.get('on', ci.get(True))
        self.assertEqual(ci_trigger['push']['branches'], ['main', 'r18-candidate'])
        for job, action in [('build', 'actions/upload-artifact@'),
                            ('publish', 'actions/download-artifact@')]:
            step = next(step for step in self.workflow['jobs'][job]['steps']
                        if step.get('uses', '').startswith(action))
            self.assertEqual(step['with']['name'], 'r18-system-gui-candidate')
        builder = (ROOT / 'packaging/flatpak/build-candidate.py').read_text()
        self.assertIn('--default-branch=r18-candidate', builder)
        self.assertIn('f"app/{APP}/x86_64/r18-candidate"', builder)
        self.assertNotIn('r13-candidate', builder)
        self.assertNotIn('r15-candidate', builder)
        self.assertNotIn('r15.1-candidate', builder)
        self.assertNotIn('r16-candidate', builder)
        self.assertNotIn('r16.1-candidate', builder)
        self.assertNotIn('r16.2-candidate', builder)
        self.assertNotIn('r16.3-candidate', builder)
        self.assertNotIn('r17', builder)

    def test_runner_paths_are_evaluated_on_the_build_step(self):
        build = self.workflow['jobs']['build']
        self.assertNotIn('runner.', json.dumps(build['env']))
        step = next(step for step in build['steps'] if step.get('id') == 'build')
        self.assertEqual(step['env'], {
            'XDG_DATA_HOME': '${{ runner.temp }}/candidate-flatpak-data',
            'XDG_CONFIG_HOME': '${{ runner.temp }}/candidate-flatpak-config',
            'XDG_CACHE_HOME': '${{ runner.temp }}/candidate-flatpak-cache',
        })

    def test_credential_boundary_and_pr_head(self):
        workflow = self.workflow
        self.assertEqual(workflow['permissions'], {'contents': 'read'})
        self.assertEqual(workflow['jobs']['build']['permissions'], {'contents': 'read'})
        publisher = workflow['jobs']['publish']
        for step in publisher['steps']:
            self.assertNotIn('run', step)
            self.assertNotIn('checkout', step['uses'])
            self.assertRegex(step['uses'], r'@[a-f0-9]{40}$')
        self.assertIn("github.event_name == 'push'", publisher['if'])
        self.assertIn('vars.R18_CANDIDATE_REVIEWED_SHA == github.sha', publisher['if'])
        var = 'vars.R18_CANDIDATE_REVIEWED_SHA'
        self.assertIn(f'{var} != github.sha', workflow['jobs']['register']['if'])
        self.assertIn(f'{var} == github.sha', workflow['jobs']['build']['if'])
        for job in ['build', 'publish']:
            self.assertEqual(workflow['jobs'][job]['env']['REVIEWED_SHA'], '${{ ' + var + ' }}')
        self.assertNotIn('secrets.', json.dumps(workflow['jobs']['build']))
        self.assertEqual(workflow['concurrency']['group'], 'r18-gui-candidate-publication')
        self.assertNotIn('R16_1_', json.dumps(workflow))
        self.assertNotIn('R16_2_', json.dumps(workflow))
        self.assertNotIn('R16_3_', json.dumps(workflow))
        self.assertNotIn('R17_', json.dumps(workflow))
        self.assertNotIn('R16_CANDIDATE', json.dumps(workflow))
        ci = yaml.safe_load((ROOT / '.github/workflows/ci.yml').read_text())
        self.assertEqual(ci['permissions'], {'contents': 'read'})
        for job in ci['jobs'].values():
            checkout = next(step for step in job['steps'] if step.get('uses', '').startswith('actions/checkout@'))
            self.assertEqual(checkout['with']['ref'], '${{ github.event.pull_request.head.sha || github.sha }}')
            self.assertEqual(checkout['with']['submodules'], True)
            self.assertFalse(checkout['with']['persist-credentials'])
            self.assertRegex(checkout['uses'], r'@[a-f0-9]{40}$')


if __name__ == '__main__':
    unittest.main()
