# Context: reproducible evidence

Load this context for computational claims:

- Commit the exact source/generator, canonical output or certificate, report, and checksum manifest
  together.
- Record the command, working directory, inputs, parameters, conventions, versions, seeds, exact
  counts, trust boundary, and independent replay or reason none exists.
- Hash every load-bearing script, input, and output; record byte counts as well as SHA-256 values.
- Keep serialization deterministic and provide a check mode where practical.
- Distinguish a finite exhaustive result from a general theorem, and state a bounded negative with
  its domain and termination rule.
- The report interprets the result; the output is not self-interpreting, and a hash proves identity
  of bytes rather than correctness of their mathematical interpretation.
