# C06-1b: redactor argv path (stage 3, stage 6, `redact_argv`)

Spec: `docs/superpowers/specs/2026-12-19-c06-process-tree-and-args.md` (stages 2 to 10,
"Nesting caps", "Entry points", test plan item 1 "Shape corpus", 2 and 3).
Builds on C06-1a (`redact.rs`, `DepthBudget`, the leaf rules). No wiring, store,
settings, wire message, capability, gRPC or translator change: nothing here is
reachable from a running bridge yet.

## Goal

The second public entry point, `redact_argv(argv, owner_home) -> Redacted`:
stages 1 to 10 on an argv. It adds stage 3 (wrappers, shell strings, command
splitting, the "table applies from every place" rule, leftover rescan) and
stage 6 (the small per-program flag table).

## Design

One `Scan` over all kept elements joined with `\n`, plus one range per element.
This reuses `scan_words`, the whole-line rules, `tokens::scan` and `home::scan`
unchanged. `\n` ends the header and JSON rules at an element boundary.

- Stage 1 first: keep `MAX_ARGS` elements (the rest count in `args_omitted`),
  then `bound_input` and the hazard strip per element. A cut token is marked.
- The quote-aware split never runs over the joined text (a stray quote in one
  element would swallow the others). Top-level words are the element ranges.
  Quote-aware splitting is used only on command strings and leftover elements.
- `spans.rs` gets `render_segments`: merged spans are clipped to each element
  range, so output elements always line up with input elements.
- Stage 2 step 3 is done after rendering, per element: a command string maps
  each control whitespace char to one space; any other element collapses each
  run of control whitespace to one space.
- Output caps after rendering: 1024 chars per argument (`…`, `args_truncated`),
  8192 total (later arguments are omitted and counted), final
  `strip_display_hazards`.
- A stage error returns no args and `withheld: ["args:redactionFailed"]`
  (`try_redact_argv` exposes the error and the step counter).

New modules under `crates/snitchwatch-bridge/src/redact/`:

| file | content |
|---|---|
| `argv.rs` | entry points, joined text, output assembly |
| `command.rs` | stage 3 walk: rows from every table word, shells, wrappers, leftovers, caps |
| `wrappers.rs` | the fixed wrapper option/value table and the program identification |
| `shell.rs` | shell option parsing, the command splitter, unquote |
| `programs.rs` | the stage 6 table |

Tests: `argv_tests.rs` (shape corpus, spec test 1, plus a small step-bound and
fail-closed guard), `argv_unit_tests.rs` (shell options, splitter, wrapper walk).
**Spec tests 2 and 3 (the canary property test and the fuzz/robustness test) move
to the follow-up C06-1c**: this change is far over the 1200-line limit. They are
written and passing on a local branch (`feat/c06-1c`); the fuzz run found and
fixed a real panic here (an empty last element after `--password`).

## Readings chosen where the spec is open (also in the PR body)

- **"The program cannot be identified"** (the every-row fallback): after skipping
  wrappers, their options and `NAME=value` words, there is no program word, or
  the first word left starts with `-`, or the wrapper cap was hit. A plain first
  word that is not in the table (`ls -p x`) is an identified program: no row.
  The fallback also never fires when any word is in the table.
- **Rows, linear time.** Walking words left to right, each table word turns its
  row on until the next command separator word; every active row looks at each
  word. This is the spec's "from each place" rule without quadratic cost.
- **`ssh HOST STRING...`**: each word after the host is processed both as a
  command string and as part of an argv, and the words are also read as one joined
  command string (`walk.remote`): the remote shell joins them with spaces.
- **Quote-or-backslash union for shell strings**: the plain split is scanned with
  stages 4, 5, 7, 8, 9 and the table-anywhere rule; the every-row scan is only
  for a splitter failure (an unbalanced quote) and for a cap hit.
- **Header across argv words** (#485 LOW): an element that ends in a sensitive
  header name and a colon hides the following words of the same command.
- **Table word detection** trims leading `"'$(\`{` and trailing `)"'` so the
  plain split sees `"$(mysql`.
- **Spec fix, OD6**: it said the table applies "from the first listed program";
  stage 3 says "from every word, each its own row". OD6 is amended.
- Spec amendment for #485 LOW: `fish -c` takes an argument, a cluster ending in
  `o`/`O` takes the next word, and the header rule is scoped across argv words.

- **Review round 6** (HIGH and cheap MEDIUM findings):
  - An attached command string (`env -Scmd`, `su -ccmd`) is located in raw text
    only when its quote-free prefix matches; otherwise the whole word is scanned
    with every row. Slicing uses `str::get`, so a quote or a multibyte character
    can no longer land inside a character.
  - The shell option scan is memoised per command (`StringIndex`: each state
    `(word, c seen)` once), linear, and its work is ticked.
  - The plain pass over a shell string also runs with `; | & ( ) \`` cut out
    (`don't;curl -u x`), and a redirection's `&` (`2>&1`, `&>f`) is not a
    separator.
  - `ssh HOST W1 W2...` is processed joined (the spec text is restored; the
    per-word form lost the option context); `ssh -- HOST ...` reads the host.
  - Short clusters for the getopt rows; two rows may share a flag.
  - A sensitive `NAME=value` wrapper word hides the whole element; an auth
    scheme at the end of an element reaches the next element; the comma-list
    flag rule runs per element; a shell recursion uses the wrapper budget left
    at its position.
  - Not fixed here, tracked on the PR: the property and fuzz tests (C06-1c)
    must land before C06-2 wires the redactor into the intake.

## Risks

- Nested scans multiply work (shell 3, rescan 2, plus quote and plain passes).
  Mitigation: a step counter, fail closed, a test that a maximally nested
  legitimate argv stays under budget.
- Over-redaction by design (every-row fallback, `-p` after `login`).
- `$(` inside double quotes is not split (no expansion); a plain-split word
  `"$(mysql` still reaches the table through the trim rule. Anything else is a
  `KNOWN_MISSES` entry.

## Wire and capability impact

None. Pure module, no I/O. `lib.rs` is untouched (the module already exists).

## Test plan and mutation checks

Failing tests first (a stub `redact_argv` returns the args unchanged). Then each
new guard is flipped by hand and the failing test names are recorded in the PR:
a wrapper row, `-c` takes no argument, each `DepthBudget` call site, the run
collapse, the per-element quote split, the cut marker, the table-anywhere rule,
the every-row fallback condition.

## Review round 7 (adversarial and Codex findings on the PR head)

Fixed, each with a failing row first in `redact/review7_tests.rs`:
- `rescan` also scans the element with the command separators cut out
  (`shell_plain_split`), still without the every-row fallback: `watch
  'true;mysql -p...'`, `gcloud ... --command=cd /app;mysql -p...`, `pssh`.
- A wrapper cap hit scans each over-deep element with whitespace as free text
  (stages 4 to 9, every row), as the spec says.
- `runuser --user U` and `--user=U` set the user flag like `-u`.
- A login shell's `argv[0]` (`-bash`) is a shell and is not "unidentified".
- fish `--command STRING` and `--command=STRING`.
- A redirection (`curl>out`, `mysql<in`, `&>f`, `>|f`) starts its own word and
  `>|` is not a pipe, in both splitters.
- The header-name-across-words rule accepts spaces around the colon; curl's `#`
  flag does not end a cluster.
- Only the newline that joins `ssh` words reads as a space; every element of
  the joined command keeps its whitespace; a clipped empty element is neither
  rewritten nor counted.

Not fixed here (listed in the PR comment): quote removal before flag matching
(`curl -'u'`), getopt abbreviations, `Authorization: Bearer` scheme extension
across elements, the `ssh` remote budget (charging it once deepens the
adversarial worst case to about 0.63 of the step limit), the JSON rule across
the element join, a separator word taken as a separated value. (`mysql "-p"` was
listed here and is fixed since round 7: round 10 pins it with tests.)

## Review round 8 (PR #498)

- Whole-text rules: a value still open at a line break inside one argv element
  (JSON object, array or string) is hidden to the end of that element, and a
  spaced assignment reads across such a break (`Scan::is_soft_break`,
  `Scan::element_end`). This is the fail-closed reading of spec stage 2 step 3
  (control whitespace in a plain element is a space) without knowing yet which
  elements are command strings.
- Escaped quotes in a command string (`\"`) add an every-row pass over the plain
  split, and `basename` drops a trailing backslash: the outer layer's escapes are
  not removed before the inner string is split.
- Redirection operators and their operands leave the command's argv before the
  flag rules (`curl -u >out me:pw`); `env -S STRING` appends the words after the
  last string to the split words. Earlier `-S` strings do not (a quadratic cost).
- `mysql`: `-p` at the end of a short cluster. A header name that ends in an auth
  scheme at the end of an element reaches the next element.
- Not fixed here: `JSON` and spaced-assignment scans can still hide an unrelated
  next element when a value is open at an element end (over-hiding only);
  fish `--command=` prefix with an ssh port; separators in the quote-triggered
  fallback; a wrapper that consumes every word; property and fuzz tests (C06-1c).

## Review round 9 (PR #498)

- A line continuation (`\<LF>`, `\<CR><LF>`) is removed text in every splitter
  and in `unquote`: it neither starts nor ends a word. The plain split has both
  readings (removed, and whitespace).
- `$'...'` is not decoded. A command string that is one or holds one gets one
  more pass with every escape (`\n`, `\t`, `\xHH`, `\NNN`, `\uHHHH`) cut out as a
  word break and every row on (`split::ansi_split`).
- `mysql` clusters end only at `u h P S` (the letters every program of the
  family agrees on); the client family is in the table (spec amended).
- `env -S`: its own splitter (`split::env_split`) is scanned **and** the shell
  reading, so `;` `&` `|` `>` inside a password are one word, and the trailing
  words are literal and no longer scanned a second time (work budget).
- fish `--command=STRING` is parsed from after the `=`. Leftover (rescan)
  elements drop redirections. `{fd}>f` is a redirection. `<<-` takes its
  delimiter. A command substitution ends only itself: the words around it are
  one command again after `)`. `\>|` is not a clobber.
- Headers: a line break inside one plain element is a space to the header rule
  and to `name=<LF>value`; a scheme word with a trailing space reaches the next
  element; a JSON string that ends in an escaped backslash is closed.
- New rows in `KNOWN_MISSES`: `sudo -S` on stdin, `htpasswd -b`, a here-string,
  `${IFS}`, abbreviated `--passw=` and `--pas=`.

## Review round 10 (PR #498)

- A table program written straight after `=` (`--command=mysql`,
  `-oRemoteCommand=curl`, `NAME="sshpass`) now turns its row on: the table
  lookup tries the basename of the text after the first `=` of a word
  (`programs::after_equals_bit`). Rows in `review10_tests.rs`, plus a
  must-survive bound (`--name=mysql` with no flag after it).
- `ssh` short options `-B` and `-P` take a value (wrappers table).
- Tests for guards that had none: `flag_start` (quoted flag names in a shell
  string) and the `-bash` login-shell argv[0] trim. Each was mutated and fails.
- `KNOWN_MISSES` gained the realistic credentials outside the OD6 table
  (curl `-x`, mongosh, lftp, vault, skopeo, redis-cli `AUTH`), positional and
  non-connecting shapes, a continuation inside a flag name and a JSON body
  escaped twice.
- Not fixed here, tracked in the PR comment: the step budget on long
  ssh/shell nesting (fails closed), `--data-urlencode` with a spaced value,
  fish attached `-c`, `>(...)`/`<(...)` splitting, literal `|` in `env -S`,
  over-redaction cases, and C06-2 running the redactor off the gRPC verdict path.

## Review round 11: fail closed instead of another shape patch

Six rounds each found a new leaking shell shape, so the parser no longer decides
alone what is safe. `redact/uncertain.rs` lists what it cannot model with
certainty (substitutions, backticks, `${`, here-docs, an unclosed quote, `eval`,
a variable as a word, a program glued to a short option or after `=`, several
words in one element after a table program, a cluster whose value option comes
before the flag letter). The first such offset goes into `Scan::flag_uncertain`,
and `command::gate` then reads everything from there to the end of the argv as
free text with every row (spec stage 3, "Uncertainty fails closed"). The
precise pass still runs; the results are unioned.
- Tests: `failclosed_tests.rs` (seeds x shell shapes corpus, the reported
  shapes, a step bound for trigger-only input), `uncertain_tests.rs` (each
  predicate, and one row per trigger that leaks without it). All 21 mutants of
  the new guards are caught.
- Changed expectations: `curl -oumask:x` and `-dusername:x` now over-hide (the
  cluster is not placed with certainty); `sh -c 'm=mysql; $m -pS3cret'` left
  `KNOWN_MISSES`.
- CI: `threat_feeds::parse_tests::arbitrary_bytes_never_panic` asserted a
  non-empty list, but a comment-only body (`;`) is a valid empty list since
  #489; the assertion is relaxed and the seed pinned in `proptest-regressions`.
  `threat_feeds` is the same on `origin/main`, which has the same latent flake.
