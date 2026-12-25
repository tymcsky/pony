count.js prints how many words a file has. Add these options, which can be combined and can come before or after the file:

- `--lines` counts lines instead of words. A line break at the end does not start another line.
- `--unique` counts each different word or line once.
- `--ignore-case` treats upper and lower case as the same. It only matters together with `--unique`.
- `--json` prints `{"count": N}` instead of the bare number.

An option that does not exist must print a message to standard error and end with exit code 2.
