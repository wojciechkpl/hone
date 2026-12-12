# Deviations from the pre-registration

Every change made after the pre-registration tag, with the date, the reason and
the runs it affects. An empty list means none.

| date | change | reason | affected runs |
|---|---|---|---|
| 2026-12-11 | Task image IDs after the tag differ from `results/logs/images-before-tag.txt` for all three images (`images-after-tag.txt`). `hc-mini` and `hc-redteam` have the same layers and config as before (built from the 2026-11-23 cache): Docker 29.10.1 uses the containerd image store, which gives every build a new ID (checked: a rebuild of `hc-mini` with no change got a new ID with identical layers and config). `hc-tools` was rebuilt because its build context copies `hcbench/__pycache__` (there is no `.dockerignore`); all 24 `hcbench/*.py` files in the image match the tagged checkout by sha256. | `make stack` from the tagged code (runbook step 10); the runbook's ID check assumes a cached build keeps its ID | all runs; no change in task images, `hc-tools` differs only in compiled `.pyc` files |
