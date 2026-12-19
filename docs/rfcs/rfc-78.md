# RFC-78: Pure Compaction Planner and Cost Model (`std/compaction_plan.wilo`: Leveled and Tiered/Universal)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-63 (`docs/rfcs/rfc-63.md`), RFC-70 (`docs/rfcs/rfc-70.md`), RFC-75 (`docs/rfcs/rfc-75.md`), RFC-76 (`docs/rfcs/rfc-76.md`)
- **Target:** Pure-Wilo (`^pure`) deterministic compaction strategy engine and write-amplification cost model in `std/compaction_plan.wilo` (zero compiler changes)

---

## 1. Summary

In an LSM-tree, background flushes accumulate overlapping L0 SSTables and tombstone-heavy runs that degrade point-read latency, inflate space amplification, and widen range scans. Traditional storage engines tangle compaction selection with mutable file handles, background scheduler threads, and ad-hoc heuristics—making compaction behavior non-deterministic and difficult to test or formally verify.

RFC-78 introduces **`std/compaction_plan.wilo`**, a **100% pure (`^pure`), zero-I/O compaction planner** that takes an immutable `(Version)` (RFC-76) and a `(CompactionConfig)` and deterministically produces an `(Option CompactionJob)` paired with an explicit `CompactionCost` estimate.

### Goals
- **Pure, deterministic planning:** Given identical `(Version)` and `(CompactionConfig)`, `compaction-plan` always selects the exact same `CompactionJob` with zero side effects or hidden RNG/clock state.
- **Dual compaction policies:** Support both **Leveled Compaction** (RocksDB/LevelDB style, optimizing read and space amplification) and **Tiered / Universal Compaction** (write-optimized sorted-run merging).
- **Zero-rewrite trivial moves:** Detect when a single source SSTable has zero key-range overlap with `target_level` (and bounded grandparent overlap), allowing RFC-79 to promote the file purely in `MANIFEST` metadata with `1.0x` write amplification.
- **Grandparent overlap capping:** Limit output file spans so future compactions from `L_{i+1}` into `L_{i+2}` never trigger cascading full-level rewrites.
- **Fast interval selection:** Leverage RFC-63 `FingerTree` max-key monoidal annotations for `O(log n + k)` overlapping-SSTable queries on sorted levels `L1..Ln`.
- **Zero compiler changes:** Pure Wilo using existing ADTs, records, `Ord`/`Eq`, `Vec`, `Option`, `FingerTree`, and RFC-70 sketches.

### Non-Goals
- Executing SSTable merges, writing `.sst` files, or unlinking obsolete files (RFC-79).
- Scheduling background worker threads or timers (Wilo's LSM core in RFC-81 drives compaction steps explicitly via pure state transitions).
- Blob-file garbage collection planning (RFC-80).

---

## 2. Motivation for Functional LSM Compaction Planning

Separating **planning** (RFC-78) from **execution** (RFC-79) is uniquely powerful in a purely immutable WasmGC language:

1. **Deterministic simulation & replay:** Because `Version` is an immutable persistent snapshot, the planner can evaluate hypothetical multi-step compaction schedules over in-memory `Version` states without touching a single byte of storage.
2. **Exact cost introspection:** Callers and telemetry layers can inspect predicted write amplification (`write_amp_ratio`), input bytes, and grandparent overlap before committing I/O budget.
3. **Trivial-move soundness:** Verifying that a promoted SSTable preserves disjointness of `L_{i+1}` reduces to a pure mathematical predicate over `SstMeta` key intervals (`min_key..=max_key`).
4. **Tombstone hygiene:** By tracking `num_deletes` and `has_range_dels` in `SstMeta` (RFC-75) plus optional RFC-70 sketches for key cardinality estimation, the planner can prioritize tombstone-heavy files that silently inflate read latency.

---

## 3. Data Representation & Planning Architecture

### 3.1 Configuration & Strategy Types

```clojure
(defrecord LeveledConfig
  [^i64 max_levels                    ;; e.g. 7 (L0..L6)
   ^i64 l0_compaction_trigger         ;; e.g. 4 files
   ^i64 l0_slowdown_trigger           ;; e.g. 8 files
   ^i64 l0_stop_trigger               ;; e.g. 12 files
   ^i64 l1_max_bytes                  ;; e.g. 64 MiB
   ^i64 level_size_multiplier         ;; e.g. 10
   ^i64 target_file_size_base         ;; e.g. 8 MiB
   ^i64 target_file_size_multiplier   ;; e.g. 2
   ^i64 max_grandparent_overlap_bytes ;; e.g. 10 * target_file_size
   ^i64 max_compaction_bytes])        ;; e.g. 25 * target_file_size

(defrecord UniversalConfig
  [^i64 l0_compaction_trigger         ;; minimum sorted runs to trigger
   ^i64 max_size_amplification_pct    ;; e.g. 200 (= 2.0x space amp cap)
   ^i64 size_ratio_pct                ;; e.g. 1 (% tolerance for merging runs)
   ^i64 min_merge_width               ;; e.g. 2 runs
   ^i64 max_merge_width               ;; e.g. 8 runs
   ^i64 max_sorted_runs])             ;; hard cap before forced merge

(deftype CompactionStrategy
  (Leveled LeveledConfig)
  (Universal UniversalConfig))

(defrecord CompactionConfig
  [^CompactionStrategy strategy
   ^bool enable_trivial_move
   ^f64 tombstone_density_threshold]) ;; e.g. 0.5 (50% deletes triggers cleanup)
```

### 3.2 Job & Cost Model Representation

```clojure
(deftype CompactionReason
  (L0FileCount)
  (LevelSizeScore)
  (TombstoneDensity)
  (UniversalSizeAmp)
  (UniversalSortedRuns)
  (ManualRange))

(defrecord CompactionCost
  [^i64 input_bytes
   ^i64 estimated_output_bytes
   ^i64 grandparent_overlap_bytes
   ^f64 write_amp_ratio               ;; (input_bytes + est_out) / max(1, source_bytes)
   ^bool is_trivial_move])

(defrecord CompactionJob
  [^i64 source_level
   ^i64 target_level
   ^(Vec SstMeta) source_files        ;; selected files from source_level
   ^(Vec SstMeta) target_files        ;; overlapping files in target_level
   ^(Vec SstMeta) grandparent_files   ;; overlapping files in target_level + 1
   ^i64 output_target_size
   ^i64 max_grandparent_overlap
   ^bool is_bottommost                ;; true iff no lower level overlaps output range
   ^bool is_trivial_move              ;; true iff zero-rewrite metadata promotion
   ^CompactionReason reason
   ^CompactionCost cost])
```

### 3.3 Leveled Selection Algorithm

1. **Score every level `0 .. max_levels - 2`:**
   - **Level 0:** `score(0) = (f64 (vec-len L0)) / (f64 l0_compaction_trigger)` (also boosted if total L0 bytes exceed `l1_max_bytes`).
   - **Level `i >= 1`:** `target_bytes(i) = l1_max_bytes * (level_size_multiplier ^ (i - 1))`, `score(i) = (f64 (level_bytes i)) / (f64 (target_bytes i))`.
   - Select the level with the highest `score >= 1.0` (tie-breaking deterministically toward lower level index `0 < 1 < ...`). If no level has `score >= 1.0`, scan for a file whose `num_deletes / max(1, num_entries) >= tombstone_density_threshold` (or `has_range_dels` above bottommost).
2. **Pick seed file(s):**
   - For **L0 → L1**: choose the oldest L0 file (lowest `file_id`), then transitively expand to include **all** L0 files whose `[min_key, max_key]` overlaps the union range—preserving MVCC sequence-number monotonicity across L0!
   - For **Li → L_{i+1} (`i >= 1`)**: choose the file in `Li` that minimizes `overlap_bytes(file, L_{i+1}) / max(1, file_size)` (tie-breaking by largest `file_size`, then lowest `file_id`).
3. **Compute overlapping `target_files` (`L_{i+1}`) and `grandparent_files` (`L_{i+2}`):**
   - Query the sorted level's RFC-63 `FingerTree` index in `O(log n + k)` time for `[range_min, range_max]`.
   - Optionally expand `source_files` in `Li` to include adjacent clean-boundary files if expanding does not increase `target_files` and keeps total bytes `<= max_compaction_bytes`.
4. **Trivial-move check:**
   - Eligible iff `enable_trivial_move` is `true`, `source_level >= 1` (or L0 with a single non-overlapping file), `(vec-len source_files) == 1`, `(vec-len target_files) == 0`, and `sum_bytes(grandparent_files) <= max_grandparent_overlap_bytes`.
5. **Bottommost check:**
   - `is_bottommost = true` iff no file in any level `> target_level` overlaps `[union_min_key, union_max_key]`.

### 3.4 Tiered / Universal Selection Algorithm

In Universal mode, sorted runs consist of individual L0 files (newest to oldest) followed by non-empty sorted levels `L1..Ln`:
1. **Size amplification trigger:** If `sum(bytes of all runs except oldest) * 100 / max(1, bytes(oldest)) >= max_size_amplification_pct`, schedule a full merge of all runs into the bottommost level (`UniversalSizeAmp`).
2. **Size-ratio trigger:** Starting from the newest run, accumulate consecutive runs while `(accumulated_bytes * (100 + size_ratio_pct)) / 100 >= next_run_bytes`, clamped to `[min_merge_width, max_merge_width]`.
3. **Sorted-run count trigger:** If total sorted runs exceed `max_sorted_runs`, select the cheapest prefix of `min_merge_width` runs minimizing `write_amp_ratio` (`UniversalSortedRuns`).

---

## 4. Public API & Type Signatures

Module: `std/compaction_plan.wilo` (internal helpers use `compaction-plan--*`; all records destructured via `match`).

| Function | Polymorphic Type | Complexity | Semantics |
| :--- | :--- | :--- | :--- |
| `compaction-config-leveled-default` | `(fn [] CompactionConfig)` | `O(1)` | Returns balanced Leveled defaults (7 levels, 10x ratio, 8 MiB target SST) |
| `compaction-config-universal-default` | `(fn [] CompactionConfig)` | `O(1)` | Returns write-optimized Universal defaults (200% size amp cap) |
| `compaction-level-score` | `(fn [Version CompactionConfig i64] f64)` | `O(1)` | Pure score `>= 0.0` for level `i` (`>= 1.0` means compaction needed) |
| `compaction-plan` | `(fn [Version CompactionConfig] (Option CompactionJob))` | `O(L + log N + k)` | Deterministically selects the highest-priority compaction job, or `(None)` |
| `compaction-plan-range` | `(fn [Version CompactionConfig (Option bytes) (Option bytes)] (Option CompactionJob))` | `O(L * (log N + k))` | Plans a manual compaction covering `[lo, hi]` (`None` = unbounded) |
| `compaction-plan-all` | `(fn [Version CompactionConfig] (Vec CompactionJob))` | `O(L * (log N + k))` | Returns all disjoint candidate jobs ordered by descending score |
| `compaction-overlap-files` | `(fn [(FingerTree SstMeta KeySpan) bytes bytes] (Vec SstMeta))` | `O(log n + k)` | Returns sorted-level SSTables overlapping `[lo, hi]` |
| `compaction-trivial-move?` | `(fn [CompactionConfig (Vec SstMeta) (Vec SstMeta) (Vec SstMeta)] bool)` | `O(g)` | Predicate checking metadata-only trivial-move eligibility |
| `compaction-estimate-cost` | `(fn [(Vec SstMeta) (Vec SstMeta) (Vec SstMeta) bool] CompactionCost)` | `O(s + t + g)` | Computes byte budgets and write-amplification ratio |

---

## 5. Correctness, Complexity & Pure-Functional Invariants

1. **Strict purity (`^pure`):** Every function in `std/compaction_plan.wilo` performs zero I/O and mutates zero external state; calling `compaction-plan` twice on the same `Version` returns structurally identical `CompactionJob`s.
2. **Sequence-number monotonicity (L0 closure):** Whenever an L0 file `F` is selected, every newer and older L0 file overlapping `F`'s transitive key span is included in `source_files`. No newer version of a key in `F` can ever be left behind in L0 while an older version moves to L1.
3. **Disjointness preservation:** For `source_level >= 1`, `target_files` includes **every** file in `target_level` overlapping `[min_key(source_files), max_key(source_files)]`, guaranteeing the executor's replacement files remain strictly disjoint from all untouched files in `target_level`.
4. **Bottommost soundness:** `is_bottommost` is `true` **only** when the union key range has empty overlap with all levels `> target_level`. RFC-79 relies on this invariant to drop tombstones without resurrecting shadowed keys from deeper levels.
5. **Write-amplification bound:** Under Leveled compaction with multiplier `T = 10` and `L` levels, single-level compaction writes at most `O(T)` bytes per input byte (`total WA <= O(L * T)`), and trivial moves achieve `0` data bytes written (`write_amp_ratio = 0.0`).

---

## 6. Example Usage

```clojure
;; Pure compaction planning over an immutable Version snapshot
(defn inspect-next-compaction [^Version ver]
  (let [cfg (compaction-config-leveled-default)]
    (match (compaction-plan ver cfg)
      [(None)
       (println "LSM tree is balanced; no compaction needed")]
      [(Some (CompactionJob src-lvl dst-lvl src-files dst-files _ _ _ bottom? trivial? _ cost))
       (match cost
         [(CompactionCost in-b out-b gp-b wa _)
          (do
            (print "Plan L") (print-i64 src-lvl)
            (print " -> L") (print-i64 dst-lvl)
            (print " inputs=") (print-i64 (+ (vec-len src-files) (vec-len dst-files)))
            (print " trivial=") (if trivial? (print "yes") (print "no"))
            (print " bottommost=") (if bottom? (println "yes") (println "no")))])])))
```

---

## 7. Testing & Verification Plan

1. **Deterministic score & trigger tests:** Construct synthetic `Version` trees with known file sizes and verify exact level scores, L0 trigger thresholds, tie-breaking determinism, and tombstone-density triggers.
2. **L0 transitive overlap closure:** Test overlapping L0 chains (`[a, c]`, `[b, e]`, `[d, g]`, disjoint `[x, z]`) and assert `[a, c]`, `[b, e]`, `[d, g]` are selected together while `[x, z]` is excluded.
3. **Trivial-move & grandparent cap tests:** Verify trivial move triggers when `target_files` is empty and `grandparent_overlap_bytes <= max_grandparent_overlap_bytes`, and is suppressed when grandparent overlap exceeds the cap or `enable_trivial_move = false`.
4. **Universal compaction tests:** Verify `UniversalSizeAmp`, size-ratio prefix merging, and `max_sorted_runs` fallback across skewed and uniform run-size distributions.
5. **Property & invariant checks:** For 500 pseudo-random `Version` states, verify that every planned `CompactionJob` satisfies L0 closure, complete target-level overlap coverage, and accurate `is_bottommost` classification.
