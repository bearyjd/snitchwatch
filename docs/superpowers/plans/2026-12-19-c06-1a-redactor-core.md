# C06-1a: redactor core (`redact_text`, leaf rules, `DepthBudget`)

Spec: [C06 process tree and args](../specs/2026-12-19-c06-process-tree-and-args.md),
phase C06-1. Issue #485 (items M2 and M3). This is the first half of C06-1; the
second half (C06-1b) adds `redact_argv`, the stage 3 command splitter and the
stage 6 per-program table.

## Goal

A pure module `snitchwatch_bridge::redact` with no I/O that hides common secrets
in free text, plus the pure `DepthBudget` type that C06-1b will use to bound
stage 3 nesting. Nothing is wired: no wire message, no capability, no GUI, no
caller outside tests. `redact_text` is what O04 (support bundle) will call.

## Owner decisions taken (spec recommendations)

OD4 entropy rule **on** (24+ chars of `[A-Za-z0-9+/_=-]` at >= 4.0 bits/char,
plus a fixed rule for hex runs of 32+). OD6 wrapper/flag tables are 1b. OD9 the
module is the single shared pipeline. No other decision affects this PR.

## Design decisions made here

1. **Rules emit spans, not strings.** Every stage reports byte ranges into one
   canonical string (the hazard-stripped input), each with a replacement. The
   ranges are merged (overlaps and touching ranges become one; a secret marker
   beats a home rewrite) and the line is rendered once. This makes the M2 union
   over two splits trivial: both word lists add spans to the same set.
2. **Hazard strip comes first, on the whole line** (`strip_hazards_keep_whitespace`).
   It keeps `\n \r \t \v \f`, so it cannot glue words, and it makes
   `Author\u200bization: Basic ...` visible to the header rule. The spec text
   ordered the header rule before the per-word strip; the whole-line strip is
   strictly safer and the spec is amended to say so.
3. **M2.** The quote-aware splitter never fails: an unclosed quote runs to the
   end of the text and the result reports `balanced: false`. `redact_text` runs
   the leaf stages over the quote-aware words **and** over a plain whitespace
   split, whenever the text holds a quote character. The union of spans is
   used. Running both on balanced text too is a small deliberate extension of
   the spec (M2 asked only for the failure case): two stray apostrophes
   (`couldn't ... don't`) pair up and swallow the middle of the line without
   any failure. Cost: two linear passes.
4. **M3.** `DepthBudget` is a `Copy` value with three independent counters
   (wrapper 4, shell string 3, leftover rescan 2). `enter_*(self)` returns the
   child budget or `CapHit { scope }`. Entering one scope never touches the
   others. The stage 3 splitter that uses it lands in 1b.
5. **Output of `redact_text`.** Control whitespace characters become one space
   each (words are separated, never glued); the result is capped at 8192
   characters (the total bound) with `…`. The per-argument 1024 cap is for argv
   and is a constant here only.
6. **Fail closed.** `try_redact_text` returns `Result<_, RedactError>` (a step
   budget guards against accidental super-linear work); `redact_text` turns an
   error into the fixed `[redacted: redaction failed]`. No panics: span ends
   are snapped to char boundaries.
7. `is_display_hazard` in `translator/display.rs` becomes `pub(crate)` (one
   word) so the keep-whitespace strip reuses the table instead of copying it.
   `MAX_PATH_CHARS` is 4096, the same value as the history process-path cap; it is a
   literal because the dormant-history source guard (`history/dormant_tests.rs`)
   forbids any file outside that module from naming it.

## Files

- new `crates/snitchwatch-bridge/src/redact.rs` (API, types, constants),
  `redact/{bounds,hazards,headers,names,split,spans,stages,tokens,home,depth}.rs`,
  tests `redact/{redact_tests,unit_tests,depth_tests}.rs`.
- `lib.rs`: one `pub mod redact;`. `translator/display.rs`: one visibility word.
- spec amendment (M2, M3, #485 cross reference, phased table split).

## Tests (TDD, failing first against a pass-through stub)

Table corpus per leaf rule in attached and separated form; negatives (`ssh -p 22`,
`--keyboard`, `--passive`, `--author`, `/home/<self>` vs another home, owner_home
`None`); the spec's `redact_text` table (credentials URL, `token=`, JWT, 32-hex,
`/home/other/x` hidden; host, IP, non-home path survive; newline/tab separate;
`Authorization: Basic dXNlcjpTM2NyZXQ=` and `connect password='a b' host=h`);
the zero-width header case; the M2 cases (`couldn't auth <token>`,
`couldn't auth token=S3cret`, stray `"` before `https://me:pw@h`, two stray
apostrophes); the M3 `DepthBudget` tests including the 4th-OK / 5th-CapHit
boundary and counter independence; stage 1 cut cases (touching token, cut on
whitespace, multibyte char straddling byte 16384); `KNOWN_MISSES` that fails if
a listed miss starts being redacted; proptest no-panic and a step-counter bound
(2 MiB single argument, 100,000 words).

Each new guard gets a mutation check, reported in the PR.

## Notes from implementation

- Every `-d` / `--data*` value that can hold a pair is already covered by the
  "word holds both `=` and `&`" form-body rule, so no separate forced-form mode
  exists (a mutation check showed it was dead code, and it was removed).
- Stage 9 and stage 10 depend only on character runs and path starts, not on
  word boundaries, so they run once over the whole text instead of per word.
  The result is the same as per word; the work is smaller.
- The step budget counts bytes examined by every scanner, including the token
  scans, and the adversarial test asserts the worst steps-per-byte is under half
  the limit, so a quadratic slip cannot hide behind the limit.

## Review round 1 (PR #493)

Fixed with a failing test each (`redact/review_tests.rs`): quoted values honour
backslash escapes (single quotes too, as libpq does: over-hiding wins over shell
exactness); the `"name": value` scanner runs on every line, takes `'name'` keys
and `\uXXXX` escapes, and hides a whole array or object; hazards no longer join
words (spec stage 2 amended); spaces around `:` and `=`; non-ASCII whitespace;
session-cookie names; `%74oken` names; `?` inside a query value; an apostrophe
inside URL userinfo; `--password=a;b`; RFC 9110 header names; owner-home and
other-user path spellings (`//`, `/./`, `/var/roothome`, `file://localhost`);
`Bounded` no longer prints raw input. Accepted and recorded in `KNOWN_MISSES`:
`a\u200bkey=...` (a zero-width character is deleted so `--pass\u200bword`
still reads as the flag).

## Risks

- **Entropy rule over-redaction.** The character class includes `/` and `-`, so
  a long path is one run and may pass 4.0 bits/char. Runs are maximal (no sliding
  windows, keeping it linear). Accepted by OD4; the "non-home path survives" test
  uses a short path and the entropy of long realistic paths is measured in a test.
- **False negatives** remain (the `KNOWN_MISSES` list is the honest record).
- A `sensitive-name:` colon rule hides the rest of the line (spec: value to end
  of line); log lines with `session: started ...` lose their tail. Accepted.

## Wire / capability impact

None. No message, no capability string, no GUI state, no history change, no
consent-text change, no `Cargo.lock` change.

## Review round 2 (PR #493)

HIGH: `json_value_end` pre-scanned to the end of the line for every sensitive
key and never charged it (`"sid":1,` repeated cost about n^2/16 byte visits with
an unchanged step count). The line end is now found once per line (`LineEnd`)
and every byte it visits is charged. Fixed with cached line ends, tested by
counting visited bytes.

Fixed with a failing test first: the CSI strip no longer takes a space as a
parameter byte and keeps the text after an incomplete sequence; `=>` is a
separator (spaced, quoted-key and `:name=>` forms); URL passwords holding `/`,
`?` or `#`; escaped-JSON values with an inner `\\\"`; `\'` inside libpq single
quotes (`quote_split` agrees with `quoted_end`); any non-name byte starts a
name; attached flag values run to the end of the word; ODBC `{...}` values;
JSON keys with spaces; `token[]=` query keys; whole-component shape rule
(`/root+x`, `/home/a+b`); `/usr/bin://home/x` is a path list; `scheme://token:pw@`
is not a header; owner-home matching is charged. Findings still open (LOW, or
not worth the code) are in `KNOWN_MISSES`.

## Review round 3 (PR #493)

Fixed, each with a failing-first row in `redact/review3_tests.rs`:

- HIGH: an argv written out as a list (`["--password", "x"]`, `cmd=[--token x]`,
  `(--password x)`) now hides the value. The separated flag is the last name run of
  its word after trimming wrappers, the value keeps its closing wrappers, and a
  second word list that also splits on `,` covers `["--password","x"]`.
- Cheap MEDIUM/LOW: escaped spaces and quote runs inside an assignment value,
  `password[]=` and `token[0]=` field names, scheme-relative `//user:pass@host`,
  other users' homes after `..` or under ostree `/var/home`, a path after `&&`, the
  owner-home cap applied before trimming, the redactor/store path caps tied by a test
  in the history module.
- Mutation checks run on every new guard (see the PR comment). The M2 backslash
  trigger in `redact_with_limit` is now redundant for flag rows (the flag is found as
  the last name run of a merged word); the rows stay as a pin.

Left as known misses (added to `KNOWN_MISSES` where they still miss): `;` ending an
unquoted value, ODBC braced values with spaces, `&` in header names, multi-line
arrays/objects, JSON keys with escaped quotes or long keys, surrogate-pair keys,
`/home/+private` with no owner home, ANSI `ESC[=h` eating a letter (it is a valid
terminal sequence).

## Review round 4 (PR #493)

Fixed, each with a failing-first row in `redact/review4_tests.rs` (mutation-checked):

- HIGH: a quoted value in an unspaced argv list (`["--password","blue moon"]`,
  `['--password','a,b']`) is hidden through its closing quote, bounded by the line,
  whatever the comma/space word split cut.
- HIGH: a value that is only an auth scheme word (`Authorization=Bearer tok`,
  `auth=Basic x`, `--auth Bearer tok`, `Authorization => Bearer tok`) also hides the
  next word on the line. Spec stage 8 amended.
- HIGH: the spaced assignment rule uses the escape-aware value scanner
  (`password = blue\ green`).
- MEDIUM: `name[` is charged for the bytes looked at, not the full 66-byte window; the
  adversarial test gains `a[`, `-a[`, `a[]`, `x=a[`, `a[b` and runs every unit again
  with a leading quote (both word passes).
- MEDIUM/LOW: a path right after an opening quote keeps a plain space inside its
  home-directory component (`"/home/Alex Smith/docs"`), also for the owner-home match.

Left open (tracked in a PR comment): uncharged comparison work in the home scanners,
URL port after userinfo read as a header colon, JSON string value that looks like a
flag, CSI space intermediate and NBSP at the cut, `--privatekey` and `--user` names.

## Review round 5 (PR #493)

Fixed, each with a failing-first row in `redact/review5_tests.rs` (mutation-checked):

- HIGH: several credentialed URLs in one word (`https://u:a@h1,https://v:b@h2`,
  `;`, `|`, `&`, and a first URL with no userinfo). The authority of a URL now ends
  where a second `scheme://` starts, and scanning resumes at that scheme.
- HIGH: nested and indexed form keys (`user[password]=`, `data[a][token]=`,
  `password[0][value]=`). A new `redact/brackets.rs` walks every `[...]` group after
  a name (bounded by one 66-byte budget for the whole chain, charged) and the key is
  sensitive when the name or any group is. The spaced rule uses the same module
  backward from the `=` (`token[0] = x`).
- HIGH/MEDIUM: an auth scheme is found through wrappers and quotes (`[Bearer x]`,
  `"Bearer" x`, `(Basic x)`), the credential word uses the escape- and quote-aware
  scan (`blue\ moon`, `'blue'violet`), and the closing wrappers of the list stay.
  A quoted scheme word after a separated flag extends too.
- MEDIUM: the spaced assignment uses the value scanner for quoted values as well
  (`password = 'blue'violet`); a scheme-relative URL after an opening delimiter
  or list separator is userinfo; `//token:pw@host` is not a header; the home
  scanner follows an open quote (its first word), backslash-escaped spaces, and
  punctuation inside a quoted path; `file://localhost` is matched case-insensitively.
- LOW: compound weak names (`--authkey`, `--privatekey`, ...) are strong stems (spec
  sensitive-name rules amended); JSON-escaped `:\/\/` URLs; the 8-bit C1 CSI
  (U+009B); ODBC `}}` is an escaped brace.
- LOW, kept as known misses (`KNOWN_MISSES`): a password that holds `://`, escaped-JSON
  keys with an even backslash run or a `\u` escape, standalone `Bearer x`, `invalid
  token "x"`, `password    x`, `--password'x'`, `curl -u me:pw`, `mysql -pX` (the last
  two are stage 6, which `redact_text` does not run). The owner's own home written with
  an escaped space is shown as `/home/[user]` (safe direction).
- Test-plan gaps (spec test 2): the "uncovered positions survive unchanged" property and
  a real coverage count of the corpus move to C06-1b, where `redact_argv` gives them a
  stable corpus; until then the corpus count is `KNOWN_MISSES.len()` and the
  must-hide tables are the coverage record.

Open (LOW, tracked in the PR comment): see "Known misses" above.
