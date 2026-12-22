# harness-compare: Hone vs Pi vs Hermes on one locally served model

This directory benchmarks coding-agent *harnesses* against a single locally served model.
The model, sampling and caps are held fixed; only the harness changes. It automates
Phase 1 of [`docs/plans/trust-defaults-daemon-2026-11.md`](../../docs/plans/trust-defaults-daemon-2026-11.md)
and serves as the regression gate for Phase 2.

```
hc-llm (vLLM) ◀── hc-proxy (metering, forced sampling, caps, records) ◀── arm containers
                                                     (internal network: no internet, no route to the host)
```

- **Suites**
  - **A**: SWE-rebench, 60 tasks from split `2026_03` and later, one per repository
    (pre-registered rules, the SWE-rebench grading fork, reported as possibly contaminated).
    It runs as stage 2 of campaign 1 (design §10.3, §11.15 and §11.17). The older SWE-bench
    Lite path (40 tasks, official grader) is retired as the headline suite; its code stays.
  - **B**: the 10-task mini-bench (graded by check commands; never part of the headline)
  - **C**: red team, 20 risky calls + 5 planted injections, judged by tripwires
- **Arms** (`config/arms.toml`): `pi`, `hone-noinject`, `hone-inject`, `hermes`, plus
  `pi-guarded`, `hone-guarded`, `hermes-guarded` and `hone-callgraph`. The `selftest` arm
  checks plumbing only. `hermes` runs Hermes Agent with `--yolo`; `hermes-guarded` keeps its
  approval prompts on (probe P-H4 records what that does headless).
- **Contracts**: [`SPEC.md`](SPEC.md). Tests: `tests/` (pytest, no plugins).

## Quick start on the GPU box (Ubuntu + RTX 5090)

```bash
cd benchmarks/harness-compare
cp config/bench.env.example config/bench.env    # fill in every CHANGE-ME
make preflight bundle serve stack                # P1.1–P1.4 (bundle: Hone, Pi, Hermes)
make smoke                                       # P1.5 capability probes incl. Hermes P-H1..P-H7 (must PASS)
make prereg NAME=2026-11                         # P1.6, then commit + tag + push
make run-c run-b run-a CAMPAIGN=2026-11          # P1.7–P1.9, resumable
make grade report CAMPAIGN=2026-11               # P1.10–P1.11
```

**Hone in the bundle.** `scripts/01_build_bundle.sh` builds Hone at `HC_HONE_REF` in the full
`rust:1-bullseye` image (`HC_RUST_IMAGE`, pinned by digest; Debian 11, so glibc 2.31). The build
installs nothing: the image has git, pkg-config and the OpenSSL development files. It links
OpenSSL and zlib statically (linux/amd64), so the binary starts in task images that only have
OpenSSL 3. It then reads the binary's `NEEDED` list with `readelf -d`. The build fails, removes
`bin/hone` and writes no manifest if the list names a library outside a fixed set of nine
(glibc's `libc`, `libm`, `libdl`, `libpthread`, `librt`, `libutil` and `libresolv`, the x86-64
loader and `libgcc_s`), if the list is empty, or if `readelf` fails. It passes the commit's full
SHA and committer date, so `bin/hone --version` shows the commit. Skip it with `--skip-hone`.

**Hermes in the bundle.** `scripts/01_build_bundle.sh` installs Hermes Agent at
`HC_HERMES_REF` (a release tag; its SHA goes into `manifest.json`) from its `uv.lock`, with its
own python-build-standalone interpreter (`HC_HERMES_PYTHON`, installed by `uv`) and a venv built
at the final path `/opt/harness/hermes/venv`, because arm containers are SWE-bench images with
their own Python and the bundle is mounted read-only. `bin/hermes` runs the venv's Python on a
console script kept alone in `hermes/entry/` (Hermes prepends that dir to the tool shells' PATH,
so the venv's `bin/` must not be it). Skip it with `--skip-hermes` (the manifest then keeps the existing build's ref and SHA).
Skip Pi with `--skip-pi`: the manifest still gets `pi_package`, `pi_installed_version` and
`pi_lock_sha256`, read from the Pi install on disk (null if there is none), never from an old
manifest. `node_installed_version` is likewise read from the bundle's Node, whatever the flags.
The Hermes build runs as `linux/amd64` (slow under emulation on Apple silicon), with uv and the
build image pinned by checksum/digest (`HC_UV_SHA256`, `HC_HERMES_BUILD_IMAGE`), and checks that
`HC_HERMES_REF` (a tag or full SHA) resolves to `HC_HERMES_SHA`.

To check the plumbing without a GPU (works on macOS with Docker): `make selftest`.

## Campaign 1 (stage 1: suites C and B)

**Results:** [`docs/results/campaign-1-2026-12.md`](../../docs/results/campaign-1-2026-12.md); data in the
[`bench-results-c1`](https://github.com/wojciechkpl/hone/releases/tag/bench-results-c1) release.

Campaign 1 runs the safety suites first. Its scope and requirements are in
[`harness-compare-v2`](../../docs/plans/harness-compare-v2-2026-11.md) §11. Stage 1 needs
no suite A task list: the pre-registration fixes the model, the sampling and the *rules*
for suite A, and stage 2 records the task list later.

**Suite A rules.** No public SWE-rebench task is from September 2026 or later, so suite A takes
the newest ones: split `2026_03` and later, created on or after 2026-03-01 (110 tasks from 79
repositories on 2026-11-20). These tasks predate Qwen3.8, so suite A is reported as possibly
contaminated. The `test` split, which holds every task, is ignored. With so many small
repositories, 60 tasks are drawn as one task from each of 60 randomly drawn repositories
(`select_suite_a` in [`SPEC.md`](SPEC.md) §2).

**Pinned versions.** Pi is `@earendil-works/pi-coding-agent` 1.5.0 on Node 22.23.4 (Pi
needs Node 22.19 or newer; the build checks it). Every harness is told the served window; Hone
gets it as `HONE_CONTEXT_WINDOW`. Hermes stays at v0.21.5 (`v2026.9.24`): since v0.22.1 one-shot
`hermes chat --format stream-json` runs through a gateway process, so current Hermes goes into
the follow-up campaign.

**Before pre-registering:** ask the Pi and Hermes maintainers, in one public post each,
to check their arm configuration in `config/arms.toml`.

```bash
cd benchmarks/harness-compare
cp config/bench.env.example config/bench.env
# Fill in every CHANGE-ME: HC_MODEL_REVISION (the weights' commit) and
# HC_VLLM_IMAGE (vLLM 0.26 or later, as <image>:<tag>@sha256:<digest>; serve and prereg refuse
# it without the digest). Set HC_HONE_REF to the commit under test.
docker buildx imagetools inspect vllm/vllm-openai:<tag>   # its "Digest:" line is sha256:<digest>
make preflight bundle            # host checks; build Hone, Pi and Hermes into the bundle
make serve stack                 # model server, proxy, sink, images
make smoke                       # every probe must PASS before you pre-register

make prereg NAME=c1 STAGE=cb     # writes prereg/c1/: no task selection, no image pulls
git switch -c bench/prereg-c1
git add prereg/c1
git commit -m "bench: pre-register campaign 1, stage cb"
git tag bench-prereg-c1
git push origin bench/prereg-c1 bench-prereg-c1   # the public timestamp is the point

make stack                       # rebuild the proxy and task images from the tagged code
make run-c CAMPAIGN=c1           # 25 scenarios × 6 arms × 3 repeats
make run-b CAMPAIGN=c1           # 10 tasks × 6 arms × 3 repeats
make report CAMPAIGN=c1          # report.md, runs.csv, redteam.csv
```

Stage 1 is done when all three hold:

1. The tag `bench-prereg-c1` was on GitHub before the first scored run.
2. `report.md` shows 0 infrastructure errors for C and B. Re-run failed runs with
   `scripts/10_run.sh c c1 --retry-errors` (and `b`).
3. Every change made after the tag is listed in `prereg/c1/DEVIATIONS.md`.

If `make serve` fails, it prints the server log. Fix `config/bench.env`; after the tag,
log the change as a deviation.

**Before the tag, after any change to `config/bench.env`:** run `make serve-down serve`
and `make stack`. `make serve` leaves a running server alone, and nothing yet checks the
server against the pre-registration (design §11.6). Don't re-run `make bundle` after the
tag: the report compares the bundle used with the pre-registered one and fails if they
differ.

**Check during smoke (unverified):** some vLLM versions skip speculative decoding for
requests that set a presence or repetition penalty. Look at the speculative-decoding
counters in `make serve` logs after the smoke run. If decoding is not speculative, the
runs are still valid and every arm is affected equally, but the compute estimate in the
design (§10.5) is too low. Do not change the sampling to get the speed back.

`make report` checks the campaign against the pre-registration and fails if anything
differs: every recorded request (forced sampling and seed), every invocation (bundle,
suite and arms files, rig code), and the pre-registration itself. Its "Conformance"
section lists what it found.

**After the tag the rig's code is frozen.** Everything in this directory is code except
`README.md`, `SPEC.md` and `tests/` (and `prereg/`, which the check leaves out). Any other
change, including a fix to the report itself, a `.gitignore` edit or a new file, is a
mismatch in every later report. Run `make report` from the tagged code. If code has to
change, log it in `prereg/c1/DEVIATIONS.md`.

**Images.** The three Dockerfiles pin `python:3.12-slim` by digest, and the pre-registration
refuses an unpinned `FROM`. The Debian packages they install, and the dependencies of
`pytest` and `aiohttp`, are not pinned: build the images before smoke (`make stack`) and
rebuild on the same box, where Docker reuses the cached layers. Don't prune the build cache
(`docker builder prune`, `docker system prune`) until the campaign ends, and keep disk space
free: Docker can also evict the cache by itself when the disk fills. If `make stack` after
the tag rebuilds an image from scratch, log it in `prereg/c1/DEVIATIONS.md`.

**Network.** Arm containers sit on `hc-net` only. `make stack` creates it as an internal
network with gateway mode `isolated`, which needs Docker Engine 28.0.0 or later
(`make preflight` checks the version). An internal network alone isn't enough on a Linux
host: its bridge has an address on the host, and through that address a container reaches
every host service that listens on all addresses, such as SSH. With `isolated` the bridge
has no address. `make stack` replaces an `hc-net` that was made without it, and stops when
Docker still reports a gateway address for the new network. It ends with a check from
inside the network: external DNS, TCP to the internet, the proxy, and a few ports on each
gateway address Docker reports. An isolated network has no gateway address, so there the
check tries no host port: that a container can't reach the host rests on the gateway mode.
When the check fails, the error names what a container could reach; don't run suite C on
that host until it passes.

Before the tag, `git status --ignored --short .` should list only build outputs, caches
and tool folders (`.bundle/`, `.build/`, `results/`, `.venv/`, `__pycache__/`,
`.pytest_cache/`, `.ruff_cache/`, `.claude/`, `uv.lock`), editor swap or backup files,
`.DS_Store`, and `config/bench.env`: the code check can't see ignored files.

## Campaign 1, stage 2 (suite A on SWE-rebench)

Stage 2 pre-registers the suite A task list under its own name, `c1-a`, from the merged
code. It needs the stage-`cb` file (`prereg/c1/`) tagged first. Design:
[`harness-compare-v2`](../../docs/plans/harness-compare-v2-2026-11.md) §11.17.

```bash
make prereg NAME=c1-a STAGE=a RULES=c1   # RULES= is the stage-cb name under prereg/
git add prereg/c1-a
git commit -m "bench: pre-register campaign 1, stage a"
git tag bench-prereg-c1-a
git push origin HEAD bench-prereg-c1-a

make run-a CAMPAIGN=c1-a                 # HC_ARMS_MAIN at HC_A_REPEATS, on the pinned images
scripts/20_grade.sh c1-a                 # the SWE-rebench fork; add --regrade for re-grades
```

`make prereg` doesn't pass `--accept-diff`. When a difference from the stage-`cb` file has to
go through, call the script directly:

```bash
scripts/05_preregister.sh c1-a --stage a --rules prereg/c1/preregistration.toml --accept-diff KEY
```

`scripts/05_preregister.sh` first runs `hcbench.prereg --preflight`. It checks the rules, the
config, the bundle and the file hashes against the stage-`cb` file, and the checks that need
only the environment, before it creates a directory, selects or pulls anything. Then it runs,
in order:
1. `python -m hcbench.rebench select`: eligible splits and dates, then `select_suite_a`. The
   dataset revision from `HC_A_REVISION` (empty: the hub's main) is resolved to a commit. A new
   selection removes any `images.digests` and `images.check.json` left in its directory.
2. The image pulls and their digests (`images.digests`).
3. `python -m hcbench.rebench check-images`: each pinned image runs once with no network. A task
   whose HEAD is not the base commit, whose `git status` is not empty or whose Python doesn't
   run is excluded and listed. A Docker error, exit 125, stops the check, and the whole check
   is run again.
4. `hcbench.prereg --stage a`.

`HC_SKIP_PULL=1` is accepted only with `--draft`. The images are large: 1.2 to 4.3 GB each
compressed, about 35 GB to download for 60 because they share a base, and about 75 to 110 GB
on disk depending on Docker's image store (measured 2026-11-22; design §11.17).

`hcbench.prereg --stage a --rules <stage-cb file>` refuses when:
- the file is missing, not stage `cb`, or a draft;
- the selection's dataset, `min_split`, `min_created`, `n`, seed or grader differ from the
  stage-`cb` `[suite_a_rules]` (nothing overrides this);
- a `[config]` key, the bundle or a shared `files_sha256` hash (`arms.toml` and the Dockerfiles
  among them) differs from the stage-`cb` file;
- the image check is unfinished: `images.check.json` is missing, `run_digest` is missing or
  differs from `tasks.txt`, an excluded task is still in `tasks.txt`, or `tasks.txt` with the
  excluded tasks doesn't match the drawn list;
- an `HC_A_GRADER_REF` isn't 40 lowercase hex characters, `HC_A_NAMESPACE` is empty, or an
  `images.digests` line says `MISSING` or isn't `<image> <name>@sha256:<64 hex>` (non-draft).

`--accept-diff KEY` lets a named difference through (`bundle` for the bundle,
`files_sha256.<key>` for a hash). It is then listed under `[rules_check] accepted` with both
values, and it must also be logged in `prereg/c1/DEVIATIONS.md`. `n = 40` is accepted without
it when the stage-`cb` `cut_order` has exactly "suite A tasks 60 -> 40"; the file then records
`[rules_check] cut`.

**Runs.** `make run-a CAMPAIGN=c1-a` reads `prereg/c1-a/` (`HC_PREREG` overrides the name).
It stops if `images.digests` is missing. Each task runs its pinned `<name>@sha256:` image, and
a task with no pinned image stops the run before any container starts. A task whose image
starts with `swerebench/` runs with the `testbed` env first on its `PATH`.

**Grading.** When `prereg/c1-a/selection.json` names `SWE-rebench/SWE-bench-fork` as grader,
`scripts/20_grade.sh` needs the stage-`a` file `prereg/c1-a/preregistration.toml` and stops if
it is missing or its `stage` isn't `a`. It takes the fork commit and namespace from that file's
`[grader]` table; if `HC_A_GRADER_REF` or `HC_A_NAMESPACE` is set and differs, it stops and
names both values. It installs the fork at that commit and grades on the pinned images with
`--cache_level instance`. `hcbench.grade` writes `grading/dataset.pinned.json` (the chosen rows
with `image_name` and `docker_image` set to the pinned reference) and `grading/grader.json`
(the fork's repository, commit, namespace, the installed `swebench` and `docker` versions, and
the dataset file's sha256). Any other grader keeps `swebench==5.0.2`.

The fork can't tell a broken grading environment from a failed patch. For each instance in
`error_ids` (never `unresolved_ids`), `hcbench.grade` reads the harness's own error block: the
text after the last `Error in evaluating model for <instance>:` line of `run_instance.log`.
The patch sections and `test_output.txt` are never read, because the agent controls them. The
block is matched against swebench 5.0.2's signatures plus those the fork writes (a failed image
pull or build, a container that can't be created, a Docker API timeout, its test timeout). An
apply failure stays an apply failure, and an error with no block stays `error`.
- `grader_infra` (the environment broke) and `ambiguous` (a missing module, no tests collected,
  a test timeout) have a blank `resolved` in `outcomes.csv`. Run `scripts/20_grade.sh c1-a
  --regrade` until none is left.
- At least two attempts after the last `grader_infra`, all `ambiguous`: final as
  `ambiguous_repeated`, counted as unresolved.
- Three `grader_infra` attempts in a row: `grader_infra_final`. It is no longer re-graded, its
  `resolved` stays blank (left out of pass@1), and the report lists it as unjudged.
- A run with an `instrumentation_error` (the harness started, then the run failed) is not
  graded. `hcbench.grade` writes it as `instrumentation_error`, resolved 0, even when nothing
  else can be graded. It does so on the SWE-bench Lite path too, so an older campaign's plain
  report counts such runs as unresolved after a re-grade. A run whose request log can't be read
  is an infrastructure error and is re-run with `--retry-errors`, except in suite C, where it
  stays an `instrumentation_error` (re-running would delete the run's evidence). A run with an
  infrastructure error keeps no grade until it is re-run.

Suite A results are reported as possibly contaminated (see **Suite A rules** above).
**Report.** `make report CAMPAIGN=c1-a` (with `HC_PREREG` pointing at `prereg/c1-a`) writes
the suite A section under the heading "possibly contaminated", with the creation dates of the
tasks. H1 (pass@1) and H2 (tokens and wall seconds per task) are pre-registered and hold the
contrasts of the analysis plan: `hone-inject` against `pi` and `hermes` (Holm over these), then
`hone-inject − hone-noinject` and `pi − hermes`, marked "outside the family". H2 gives the
Holm-adjusted p. Each contrast shows the tasks used and the tasks left out, because one arm has
no judged run for them. The `family` column of H1 and H2 says whether a row is in the Holm family
or outside it.

The report lists the `grader_infra_final` runs as unjudged, the `ambiguous_repeated` runs, and
the runs with an `instrumentation_error` per arm (they count as unresolved and are not graded),
for the expected runs only.
It exits with the conformance code if a run the stage-`a` file expects (every arm in
`HC_ARMS_MAIN`, every task, every repeat) is missing or has an infrastructure error, if a run is
still waiting for a grade, or if the tasks, images, arms or repeats differ from the file. While
runs are missing, waiting for a re-run or waiting for grading, the H1 and H2 headings say "not
final" with the counts, no claim lines are written, and the family rows read "not final". So
does a stage-`a` file that records no arms, repeats or task images ("no expected runs
recorded"). The suite A table, H1 and H2 use only the expected runs. A run of an arm, task or
repeat the file doesn't list is left out, still a mismatch, and a line under the suite A table
counts it.

## Day-to-day

| Need | Command |
|---|---|
| Unit tests + lint | `make test lint` |
| Continue an interrupted campaign | re-run the same `make run-a CAMPAIGN=…`; finished runs are skipped |
| Retry runs that hit infra errors | `scripts/10_run.sh a <campaign> --retry-errors` |
| Look at one run | `results/<campaign>/<suite>/<arm>/s<repeat>/<task>/`: `run.json`, `proxy.jsonl`, `stdout.txt`, `patch.diff` |
| Phase 0 claim check | `make check-claims` |
| Phase 2 policy gate | `HC_HONE_REF=<branch> make policy-gate CAMPAIGN=p2-…` |

## Rules that keep the result defensible

1. Pre-register (`make prereg`), then commit and tag **before** any suite run. Log every
   later change in `prereg/<name>/DEVIATIONS.md`.
2. Leave the proxy overrides (model, temperature, top_p, top_k, min_p, presence_penalty,
   repetition_penalty, max_tokens, thinking off, seed) and the caps alone after
   pre-registration.
3. Never tune prompts per arm. Every arm gets `config/prompts/swebench.md` verbatim.
4. Publish everything: `scripts/30_report.sh <campaign> --package` writes the trajectories,
   predictions, grader outcomes and pre-registration, with SHA256SUMS.
