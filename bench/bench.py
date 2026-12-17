#!/usr/bin/env python3
"""Benchmark runner for Wilo (inspired by Luau's bench/bench.py).

Separates Wilo compilation (`wilo build`), Wasmtime AOT precompilation
(`wasmtime compile`), and guest runtime execution (`wasmtime run --allow-precompiled`)
so compiler and JIT startup times do not pollute benchmark measurements.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

WASMTIME_FLAGS = ["-W", "gc=y,function-references=y,tail-call=y"]
RESULT_LINE_RE = re.compile(r"\|><\|(.*?)\|\|_\|\|")
DEPENDS_RE = re.compile(r"^\s*;;\s*depends:\s*(.+?)\s*$")

# Two-tailed 95% Student's t critical values by degrees of freedom (df = n - 1).
T_CRIT_95 = {
    1: 12.706, 2: 4.303, 3: 3.182, 4: 2.776, 5: 2.571,
    6: 2.447, 7: 2.365, 8: 2.306, 9: 2.262, 10: 2.228,
    11: 2.201, 12: 2.179, 13: 2.160, 14: 2.145, 15: 2.131,
    16: 2.120, 17: 2.110, 18: 2.101, 19: 2.093, 20: 2.086,
    25: 2.060, 30: 2.042, 40: 2.021, 60: 2.000, 120: 1.980,
}

USE_COLOR = sys.stdout.isatty() and os.environ.get("NO_COLOR") is None


def colorize(text: str, code: str) -> str:
    if not USE_COLOR:
        return text
    return f"\033[{code}m{text}\033[0m"


def t_crit_95(df: int) -> float:
    if df <= 0:
        return 0.0
    if df in T_CRIT_95:
        return T_CRIT_95[df]
    for k in sorted(T_CRIT_95):
        if df < k:
            return T_CRIT_95[k]
    return 1.960


def summarize_samples_ms(samples_ns: list[int], drop_slowest: int) -> dict[str, Any]:
    if not samples_ns:
        return {
            "count": 0,
            "dropped": 0,
            "mean_ms": 0.0,
            "median_ms": 0.0,
            "min_ms": 0.0,
            "stdev_ms": 0.0,
            "ci95_ms": 0.0,
            "samples_ms": [],
        }

    ordered = sorted(samples_ns)
    dropped = min(drop_slowest, max(0, len(ordered) - 4)) if len(ordered) > 4 else 0
    kept = ordered[: len(ordered) - dropped] if dropped else ordered
    ms = [ns / 1_000_000.0 for ns in kept]

    mean = statistics.fmean(ms)
    median = statistics.median(ms)
    minimum = ms[0]
    stdev = statistics.stdev(ms) if len(ms) >= 2 else 0.0
    sem = stdev / math.sqrt(len(ms)) if len(ms) >= 2 else 0.0
    ci95 = t_crit_95(len(ms) - 1) * sem

    return {
        "count": len(ms),
        "dropped": dropped,
        "mean_ms": mean,
        "median_ms": median,
        "min_ms": minimum,
        "stdev_ms": stdev,
        "ci95_ms": ci95,
        "samples_ms": ms,
    }


def run_cmd(cmd: list[str], show_commands: bool) -> subprocess.CompletedProcess[str]:
    if show_commands:
        print(colorize("CMD: ", "34") + " ".join(cmd))
    return subprocess.run(cmd, capture_output=True, text=True)


def warmup_wilo_binary(wilo_bin: Path, show_commands: bool) -> None:
    """Invoke the compiler binary once to absorb cold OS/dyld/Gatekeeper startup."""
    run_cmd([str(wilo_bin), "--help"], show_commands)


def ensure_wilo_binary(repo_root: Path, wilo_arg: str | None, no_build: bool, show_commands: bool) -> Path:
    if wilo_arg:
        path = Path(wilo_arg).resolve()
        if not path.is_file():
            sys.exit(f"error: wilo binary not found: {path}")
        return path

    release_bin = repo_root / "target" / "release" / ("wilo.exe" if os.name == "nt" else "wilo")
    if not no_build:
        res = run_cmd(["cargo", "build", "--release", "--manifest-path", str(repo_root / "Cargo.toml")], show_commands)
        if res.returncode != 0:
            sys.stderr.write(res.stderr)
            sys.exit("error: `cargo build --release` failed")
    if not release_bin.is_file():
        sys.exit(f"error: release binary not found at {release_bin} (run without --no-build or pass --wilo)")
    return release_bin


def check_wasmtime(show_commands: bool) -> str:
    res = run_cmd(["wasmtime", "--version"], show_commands)
    if res.returncode != 0:
        sys.exit("error: `wasmtime` not found on PATH (install with e.g. `brew install wasmtime`)")
    return res.stdout.strip()


def discover_benchmarks(bench_dir: Path, folders: list[str], pattern: str | None) -> list[Path]:
    files: list[Path] = []
    for folder in folders:
        p = Path(folder)
        if not p.is_absolute():
            p = bench_dir / folder
        if not p.exists():
            sys.exit(f"error: benchmark folder does not exist: {p}")
        if p.is_file():
            files.append(p)
        else:
            files.extend(sorted(p.rglob("*.wilo")))

    regex = re.compile(pattern) if pattern else None
    result: list[Path] = []
    for f in files:
        if f.name == "bench_support.wilo":
            continue
        rel = str(f.relative_to(bench_dir)) if f.is_relative_to(bench_dir) else str(f)
        if regex is None or regex.search(rel):
            result.append(f)
    return result


def parse_bench_depends(bench_file: Path, repo_root: Path) -> list[Path]:
    """Parse optional leading `;; depends: <path>...` directives relative to repo_root."""
    deps: list[Path] = []
    seen: set[Path] = set()
    for line in bench_file.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        if not stripped.startswith(";"):
            break
        m = DEPENDS_RE.match(line)
        if not m:
            continue
        for token in m.group(1).split():
            dep = (repo_root / token).resolve()
            if not dep.is_file():
                raise RuntimeError(
                    f"benchmark dependency not found for {bench_file}: {token} ({dep})"
                )
            if dep not in seen:
                seen.add(dep)
                deps.append(dep)
    return deps


def parse_bench_stdout(stdout: str) -> list[tuple[str, list[int]]]:
    parsed: list[tuple[str, list[int]]] = []
    for m in RESULT_LINE_RE.finditer(stdout):
        parts = m.group(1).split("|><|")
        if len(parts) < 2:
            continue
        name = parts[0]
        samples = [int(x) for x in parts[1:] if x]
        parsed.append((name, samples))
    return parsed


def run_benchmark_file(
    wilo_bin: Path,
    repo_root: Path,
    support_file: Path,
    bench_file: Path,
    *,
    precompile: bool,
    extra_loops: int,
    drop_slowest: int,
    show_commands: bool,
    tmp_dir: Path,
) -> list[dict[str, Any]]:
    stem = bench_file.stem
    wat_path = tmp_dir / f"{stem}.wat"
    cwasm_path = tmp_dir / f"{stem}.cwasm"
    deps = parse_bench_depends(bench_file, repo_root)

    # 1. Compile Wilo -> WAT
    t0 = time.perf_counter()
    build_res = run_cmd(
        [
            str(wilo_bin),
            "build",
            str(support_file),
            *(str(d) for d in deps),
            str(bench_file),
            "-o",
            str(wat_path),
        ],
        show_commands,
    )
    wilo_compile_ms = (time.perf_counter() - t0) * 1000.0
    if build_res.returncode != 0:
        raise RuntimeError(f"wilo build failed for {bench_file}:\n{build_res.stderr}")
    wat_bytes = wat_path.stat().st_size

    # 2. Optional Wasmtime AOT compile WAT -> CWASM
    wasmtime_compile_ms = 0.0
    cwasm_bytes = 0
    if precompile:
        t1 = time.perf_counter()
        comp_res = run_cmd(
            ["wasmtime", "compile", *WASMTIME_FLAGS, str(wat_path), "-o", str(cwasm_path)],
            show_commands,
        )
        wasmtime_compile_ms = (time.perf_counter() - t1) * 1000.0
        if comp_res.returncode != 0:
            raise RuntimeError(f"wasmtime compile failed for {bench_file}:\n{comp_res.stderr}")
        cwasm_bytes = cwasm_path.stat().st_size
        exec_cmd = ["wasmtime", "run", "--allow-precompiled", *WASMTIME_FLAGS, str(cwasm_path)]
    else:
        exec_cmd = ["wasmtime", "run", *WASMTIME_FLAGS, str(wat_path)]

    # 3. Execute benchmark (1 + extra_loops times) and aggregate samples per benchmark name
    aggregated: dict[str, list[int]] = {}
    order: list[str] = []
    for _ in range(1 + extra_loops):
        exec_res = run_cmd(exec_cmd, show_commands)
        if exec_res.returncode != 0:
            raise RuntimeError(
                f"wasmtime run failed for {bench_file} (exit {exec_res.returncode}):\n"
                f"stdout: {exec_res.stdout}\nstderr: {exec_res.stderr}"
            )
        entries = parse_bench_stdout(exec_res.stdout)
        if not entries:
            raise RuntimeError(
                f"no benchmark results found in stdout for {bench_file}:\n{exec_res.stdout}"
            )
        for name, samples in entries:
            if name not in aggregated:
                aggregated[name] = []
                order.append(name)
            aggregated[name].extend(samples)

    results: list[dict[str, Any]] = []
    for name in order:
        stats = summarize_samples_ms(aggregated[name], drop_slowest)
        results.append(
            {
                "name": name,
                "file": bench_file.name,
                "wilo_compile_ms": wilo_compile_ms,
                "wasmtime_compile_ms": wasmtime_compile_ms,
                "wat_bytes": wat_bytes,
                "cwasm_bytes": cwasm_bytes,
                **stats,
            }
        )
    return results


def format_diff(curr: dict[str, Any], base: dict[str, Any]) -> str:
    base_mean = base["mean_ms"]
    curr_mean = curr["mean_ms"]
    if base_mean <= 0.0 or curr_mean <= 0.0:
        return "n/a"

    speedup = base_mean / curr_mean
    pct = ((curr_mean - base_mean) / base_mean) * 100.0
    # Consider statistically significant when 95% confidence intervals do not overlap
    significant = abs(curr_mean - base_mean) > (curr["ci95_ms"] + base["ci95_ms"])
    text = f"{speedup:5.2f}x ({pct:+6.1f}%)"
    if not significant:
        return colorize(text + " ~", "90")
    if speedup > 1.0:
        return colorize(text + " *", "32")
    return colorize(text + " *", "31")


def print_table(
    results: list[dict[str, Any]],
    baseline_map: dict[str, dict[str, Any]] | None = None,
    compare_label: str = "vs baseline",
) -> None:
    if not results:
        print("No benchmarks matched.")
        return

    name_w = max(len("Benchmark"), *(len(r["name"]) for r in results))
    header = (
        f"{'Benchmark':<{name_w}}  "
        f"{'Mean (ms)':>10}  {'±95% CI':>9}  {'Median':>9}  {'Min':>9}  "
        f"{'Compile':>8}  {'WAT':>7}"
    )
    if baseline_map is not None:
        header += f"  {compare_label:>18}"

    sep = "-" * len(header)
    print(header)
    print(sep)

    ratios: list[float] = []
    for r in results:
        row = (
            f"{r['name']:<{name_w}}  "
            f"{r['mean_ms']:10.3f}  "
            f"±{r['ci95_ms']:8.3f}  "
            f"{r['median_ms']:9.3f}  "
            f"{r['min_ms']:9.3f}  "
            f"{r['wilo_compile_ms']:6.1f}ms  "
            f"{r['wat_bytes'] / 1024.0:5.1f}KB"
        )
        if baseline_map is not None:
            base = baseline_map.get(r["name"])
            if base is not None:
                row += f"  {format_diff(r, base):>18}"
                if base["mean_ms"] > 0 and r["mean_ms"] > 0:
                    ratios.append(base["mean_ms"] / r["mean_ms"])
            else:
                row += f"  {'(new)':>18}"
        print(row)

    print(sep)
    total_mean = sum(r["mean_ms"] for r in results)
    total_compile = sum(r["wilo_compile_ms"] for r in results)
    summary = f"Total: {len(results)} benchmarks | sum(mean) = {total_mean:.2f}ms | sum(wilo compile) = {total_compile:.1f}ms"
    if ratios:
        geomean = math.exp(sum(math.log(x) for x in ratios) / len(ratios))
        summary += f" | geomean speedup = {geomean:.3f}x"
    print(summary)


def main() -> int:
    bench_dir = Path(__file__).resolve().parent
    repo_root = bench_dir.parent
    support_file = bench_dir / "bench_support.wilo"

    parser = argparse.ArgumentParser(
        description="Run Wilo WasmGC benchmarks (compile, AOT precompile, and measure in Wasmtime)."
    )
    parser.add_argument(
        "--folder",
        action="append",
        help="Subfolder or file under bench/ to run (repeatable; defaults to tests, gc, micro_tests)",
    )
    parser.add_argument("--filter", default=None, help="Regex filter over benchmark file paths")
    parser.add_argument("--wilo", default=None, help="Path to wilo compiler binary")
    parser.add_argument("--no-build", action="store_true", help="Skip `cargo build --release`")
    parser.add_argument(
        "--no-precompile",
        action="store_true",
        help="Run .wat directly instead of precompiling to .cwasm via `wasmtime compile`",
    )
    parser.add_argument(
        "--extra-loops",
        type=int,
        default=0,
        help="Number of additional full binary invocations per benchmark",
    )
    parser.add_argument(
        "--drop-slowest",
        type=int,
        default=4,
        help="Drop the slowest N samples per benchmark to trim GC/OS spikes (default: 4)",
    )
    parser.add_argument("--output", default=None, help="Write JSON benchmark results to path")
    parser.add_argument("--baseline", default=None, help="Compare against a saved JSON baseline")
    parser.add_argument(
        "--compare",
        default=None,
        help="Compare against a second wilo binary (runs both and diffs)",
    )
    parser.add_argument(
        "--smoke",
        action="store_true",
        help="Fast smoke mode: verify every benchmark compiles and passes assertions",
    )
    parser.add_argument("--show-commands", action="store_true", help="Print executed commands")

    args = parser.parse_args()

    wasmtime_ver = check_wasmtime(args.show_commands)
    wilo_bin = ensure_wilo_binary(repo_root, args.wilo, args.no_build, args.show_commands)
    folders = args.folder if args.folder else ["tests", "gc", "micro_tests"]
    bench_files = discover_benchmarks(bench_dir, folders, args.filter)
    if not bench_files:
        sys.exit("error: no benchmark `.wilo` files matched")

    print(
        f"Wilo bench: {len(bench_files)} file(s) | compiler={wilo_bin.name} | {wasmtime_ver} | "
        f"precompile={'off' if args.no_precompile else 'on'}"
    )

    warmup_wilo_binary(wilo_bin, args.show_commands)
    all_results: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix="wilo_bench_") as td:
        tmp_dir = Path(td)
        for bf in bench_files:
            res = run_benchmark_file(
                wilo_bin,
                repo_root,
                support_file,
                bf,
                precompile=not args.no_precompile,
                extra_loops=0 if args.smoke else args.extra_loops,
                drop_slowest=0 if args.smoke else args.drop_slowest,
                show_commands=args.show_commands,
                tmp_dir=tmp_dir,
            )
            all_results.extend(res)

    baseline_map: dict[str, dict[str, Any]] | None = None
    compare_label = "vs baseline"

    if args.baseline:
        data = json.loads(Path(args.baseline).read_text(encoding="utf-8"))
        baseline_map = {entry["name"]: entry for entry in data["results"]}
        compare_label = f"vs {Path(args.baseline).name}"
    elif args.compare:
        other_bin = Path(args.compare).resolve()
        if not other_bin.is_file():
            sys.exit(f"error: --compare binary not found: {other_bin}")
        warmup_wilo_binary(other_bin, args.show_commands)
        other_results: list[dict[str, Any]] = []
        with tempfile.TemporaryDirectory(prefix="wilo_bench_cmp_") as td:
            tmp_dir = Path(td)
            for bf in bench_files:
                other_results.extend(
                    run_benchmark_file(
                        other_bin,
                        repo_root,
                        support_file,
                        bf,
                        precompile=not args.no_precompile,
                        extra_loops=0 if args.smoke else args.extra_loops,
                        drop_slowest=0 if args.smoke else args.drop_slowest,
                        show_commands=args.show_commands,
                        tmp_dir=tmp_dir,
                    )
                )
        baseline_map = {entry["name"]: entry for entry in other_results}
        compare_label = f"vs {other_bin.name}"

    print()
    print_table(all_results, baseline_map=baseline_map, compare_label=compare_label)

    if args.output:
        payload = {
            "wasmtime": wasmtime_ver,
            "precompiled": not args.no_precompile,
            "drop_slowest": args.drop_slowest,
            "results": all_results,
        }
        Path(args.output).write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
        print(f"Wrote results to {args.output}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
