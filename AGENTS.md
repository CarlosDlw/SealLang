# AGENTS.md — Phase Workflow

These rules apply to implementation phases in this repository. They complement
the global rules; where both apply, the stricter rule wins.

## 1. Three slices maximum

A phase may have at most three internal slices, named `sNNa`, `sNNb`, and
`sNNc`. Never invent a fourth slice. If a phase seems too large, cut scope
inside the three slices; do not add slices.

## 2. Every slice ends with a commit

Each slice is implemented, tested, reviewed, and committed before the next one
starts. A slice is not finished with a dirty tree, a failing check, a warning, a
`TODO`, or an untested behavior.

- Commit message: conventional English, technical, specific.
- One logical change per slice commit.
- Never add AI attribution, `Co-Authored-By`, tool names, or generated-by
  footers to commits, code, docs, or PR text.
- The user's approval to execute the phase authorizes the slice commits. It does
  not authorize push, amend, rebase, force-push, PR, or deploy.

## 3. Do not stop in the middle

Once a phase is authorized, keep going slice by slice until the phase meets its
definition of done. Do not stop to ask about implementation details that can be
decided from the code, the design notes, or the plan.

When a decision appears:

1. Read the relevant design notes and existing implementation.
2. Choose the most complete, robust, production-level option, even when it is
   the more complex one.
3. Record the decision in the phase plan and continue.
4. Stop and ask only if the decision changes the agreed public contract, risks
   data loss, or conflicts with a locked design decision.

## 4. Test intensity follows risk

Every behavior gets tests for the happy path, error paths, boundaries, empty
inputs, invalid states, and the exact diagnostics the contract promises. When a
slice contains a structural decision or a new public surface, increase the test
count substantially: cover every variant, every form, every refusal, and every
interaction between them.

A phase is not complete when the code compiles. It is complete when the promised
observable behavior is covered by tests that actually ran.

## 5. Release only

Run builds, checks, tests, benches, and examples only with `--release`. Never
generate a debug build for this repository:

```bash
cargo build --release
cargo test --release
cargo clippy --release
```

If a command does not accept `--release`, use the closest release-mode
equivalent and document it.

## 6. Long commands: synchronous, no timeout, output to /tmp

Long or heavy commands must run synchronously and wait for completion. Use
`timeout_seconds: -1` in the terminal tool. Never background them and never poll
for them.

Redirect long output to a file under `/tmp/` and inspect that file afterwards,
so the command does not need to run twice:

```bash
cargo test --release --workspace > /tmp/sNN-workspace.log 2>&1
echo "EXIT:$?"
grep -n "FAILED\|test result" /tmp/sNN-workspace.log
```

Always preserve and report the real exit status. When a pipeline is used, use
`PIPESTATUS` or capture the status explicitly.

## 7. Editing rules

- Use the editing tools for existing files. Scripts may create new files, never
  rewrite existing ones.
- Do not use `sed`, `awk`, `cat >`, Python, or shell redirection to edit source.
- Keep code, comments, tests, docs, and plans in English.
- Keep the implementation inside the approved scope. Report related problems;
  do not fix them silently.

## 8. Verification gate per slice

Before committing a slice:

```bash
cargo fmt --all -- --check
cargo clippy --release --workspace --all-targets -- -D warnings
cargo test --release --workspace
```

Run the smallest focused test first, then the full gate. Fix the cause of every
failure; never weaken a test, skip a check, or add a suppression to make the
gate pass.

## 9. Final report

Report what was implemented, the exact commands and evidence, any real
limitations, and the commit hashes. A check that did not run is reported as not
run, never as passing.
