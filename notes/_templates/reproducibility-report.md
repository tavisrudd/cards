# C<ID> — <report title>

## Scope and claim

**Claim tested:** <exact proposition or bounded computational question>  
**Domain / stop condition:** <complete finite domain, input set, or stopping rule>  
**Result strength:** <theorem / certificate / finite exhaustive result / measurement>

## Provenance

**Source revision:** <public commit or immutable source identity>  
**Working directory:** <repository-relative directory>  
**Command:** `<exact command>`  
**Environment:** <toolchain, dependency, schema, platform, seed, and parameters>

## Outputs and replay

| Experiment slug     | Source file                          | Paired output                          | Check       |
| ------------------- | ------------------------------------ | -------------------------------------- | ----------- |
| `<experiment-slug>` | `<experiment-slug>.py` or equivalent | `<experiment-slug>.json` or equivalent | `<command>` |

<Explain canonical ordering/serialization, independent replay, invariants, and any failed or
rejected arm. The script and its load-bearing output share the experiment slug; do not use a generic
output filename when multiple experiments share a C-ID.>

## Trust boundary and limitations

<State whether the result trusts a kernel, proved checker, native evaluator, external oracle, data,
or interpreter. Explain what the output certifies and what it cannot certify.>

## Hash manifest

Record SHA-256 and byte count for every load-bearing script, input, generated source, certificate,
and output in `SHA256SUMS`. Update the report and manifest atomically when any one changes.
