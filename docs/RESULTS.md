# How well does it work?

It catches many accidents, not all of them.

**15 public data-loss reports** ([commands and script](../eval/public_reports/README.md)): version 0.3.5 stopped 7 and **0.5.1 stops 12**. Of the 6 that clearly happened in auto mode, 0.3.5 stopped 2 and 0.5.1 stops 3. Neither stopped any of 12 similar harmless commands. Read this as examples, not a benchmark: the reports were hand-picked, 5 commands are partly rebuilt, and some rules were fixed because of this test. Auto mode was not re-run.

**37 more reports** ([cases and misses](../eval/public_reports_50/README.md)) that had not been run against it before: **0.4.3 stopped 28**, and 2 of 37 similar ordinary calls. It stopped none of the 3 where the agent's file write replaced a file. Version 0.5.1 stops 32, and 1 of the 37 ordinary calls, but the overwrite rules added since 0.4.3 were written after seeing these reports, so read that as coverage, not better detection.

**Blind test** of shell commands (version 0.3.5, on commands its rules had not been tuned on): it stopped 127 of 211 dangerous ones and got in the way of 10 of 167 ordinary ones. We wrote the set after reading the rules, so it is not independent.

**16 rebuilt incidents**, used as regression tests: 6 blocked, 6 sent to you for approval, 4 only logged. `roguestop replay` runs them.

**Prompt injection is the weak spot.** It catches 21–44% of plainly worded injections (version 0.4.3). Benchmarks, method and an optional local model that helps are in the [full evaluation](../EVALUATION.md).

**Speed:** each hook starts Python, which takes about 0.1 to 0.2 seconds on Linux and about 0.4 seconds on an Intel Mac in CI. It took about 0.85 seconds on the one Windows PC timed, with version 0.4.1.
