# C06-1c redactor property and robustness tests

Exercise the public argv redactor with synthetic credential canaries and benign values. Cover every fixture directly on each run and also vary wrapper and shell contexts. Require a redaction in the credential cases and preserve the full argv in the benign cases.

Run deterministic property cases over arbitrary UTF-8, lossy-decoded bytes, and mixtures of parser tokens. Check the scanner step limit and each output cap. Apply the same checks to a 2 MiB argument and a vector of 100,000 arguments. Keep the existing focused stage failure and nesting tests.

Run the new tests and the full redaction test module through Cargo. No change to redaction policy is planned.
