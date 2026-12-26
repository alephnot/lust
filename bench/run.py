#!/usr/bin/env python3
"""Lust benchmark suite.

Two measurement families:

1. runtime parity — Lust-compiled binaries vs handwritten Rust
   equivalents, release mode, best-of-N process wall time
2. compile latency — end-to-end `lust check` wall time across input sizes,
   with rustc-only baseline on comparable generated Rust for the split

Emits a table and bench/results.json. Not part of verify: benchmarks
measure, they do not gate.
"""

import argparse
import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
KERNELS = REPO / "bench" / "kernels"
REPETITIONS = 5
WARMUP = 1

def run(cmd, **kwargs):
    return subprocess.run(cmd, capture_output=True, text=True, **kwargs)

def build_lust():
    subprocess.run(["cargo", "build", "--release"], cwd=REPO, capture_output=True, check=True)
    return REPO / "target" / "release" / "lust"

def time_best(cmd, repetitions=REPETITIONS, warmup=WARMUP):
    for _ in range(warmup):
        subprocess.run(cmd, capture_output=True)
    best = None
    for _ in range(repetitions):
        start = time.perf_counter()
        subprocess.run(cmd, capture_output=True)
        elapsed = time.perf_counter() - start
        best = elapsed if best is None else min(best, elapsed)
    return best

def runtime_parity(lust, workdir):
    results = []
    for kernel in sorted(KERNELS.glob("*.lust")):
        name = kernel.stem
        rs = kernel.with_suffix(".rs")
        lust_bin = workdir / f"{name}-lust"
        rs_bin = workdir / f"{name}-rs"
        build = run([str(lust), "build", str(kernel), "--release", "--output", str(lust_bin)])
        if build.returncode != 0:
            print(f"  {name}: lust build failed: {build.stderr[:200]}")
            continue
        compile_rs = run(["rustc", "-O", str(rs), "-o", str(rs_bin)])
        if compile_rs.returncode != 0:
            print(f"  {name}: rustc failed: {compile_rs.stderr[:200]}")
            continue
        lust_time = time_best([str(lust_bin)])
        rs_time = time_best([str(rs_bin)])
        # validate outputs agree
        lust_out = run([str(lust_bin)]).stdout
        rs_out = run([str(rs_bin)]).stdout
        agree = lust_out == rs_out
        results.append({
            "kernel": name,
            "lustMs": round(lust_time * 1000, 2),
            "rustMs": round(rs_time * 1000, 2),
            "ratio": round(lust_time / rs_time, 3) if rs_time else None,
            "outputsAgree": agree,
        })
    return results

def synthetic_program(functions):
    """A program with `functions` small functions, each exercised once."""
    lines = []
    for i in range(functions):
        lines.append(
            f"(defn work{i} ((x i64)) i64\n"
            f"  (if (< x 2)\n"
            f"    (+ x {i})\n"
            f"    (+ (work{i} (- x 1)) 1)))"
        )
    calls = " ".join(f"(work{i} 3)" for i in range(min(functions, 20)))
    lines.append(f"(defn main () unit\n  (println (+ 0 {calls})))" if functions else "(defn main () unit pass)")
    return "\n\n".join(lines) + "\n"

def synthetic_rust(functions):
    lines = []
    for i in range(functions):
        lines.append(
            f"fn work{i}(x: i64) -> i64 {{\n"
            f"    if x < 2 {{ x + {i} }} else {{ work{i}(x - 1) + 1 }}\n"
            f"}}"
        )
    calls = " + ".join(f"work{i}(3)" for i in range(min(functions, 20)))
    lines.append(f"fn main() {{\n    println!(\"{{}}\", 0 + {calls});\n}}")
    return "\n\n".join(lines) + "\n"

def compile_latency(lust, workdir):
    results = []
    for size in [10, 100, 500]:
        lust_file = workdir / f"synth{size}.lust"
        rs_file = workdir / f"synth{size}.rs"
        lust_file.write_text(synthetic_program(size))
        rs_file.write_text(synthetic_rust(size))
        check_time = time_best([str(lust), "check", str(lust_file)], repetitions=3, warmup=0)
        # The baseline matches what `lust check` asks of rustc exactly:
        # metadata emission only, no codegen — the difference is the
        # lust frontend itself.
        rs_time = time_best(
            [
                "rustc", "--edition", "2021", "--emit=metadata",
                "--out-dir", str(workdir), str(rs_file),
            ],
            repetitions=3,
            warmup=0,
        )
        results.append({
            "functions": size,
            "lustCheckMs": round(check_time * 1000, 1),
            "rustcBaselineMs": round(rs_time * 1000, 1),
            "pipelineOverheadMs": round((check_time - rs_time) * 1000, 1),
        })
    return results

def check_regressions(
    parity, latency, baseline_path, max_ratio, max_ratio_delta, max_latency_delta_ms
):
    failures = []
    for row in parity:
        if not row["outputsAgree"]:
            failures.append(f"{row['kernel']}: output mismatch against handwritten Rust")
        if row["ratio"] is not None and row["ratio"] > max_ratio:
            failures.append(
                f"{row['kernel']}: parity ratio {row['ratio']:.3f} exceeds max {max_ratio:.3f}"
            )
    if baseline_path.exists():
        baseline = json.loads(baseline_path.read_text())
        base_parity = {row["kernel"]: row for row in baseline.get("runtimeParity", [])}
        for row in parity:
            prev = base_parity.get(row["kernel"])
            if prev and prev.get("ratio") is not None and row["ratio"] is not None:
                if row["ratio"] > prev["ratio"] + max_ratio_delta:
                    failures.append(
                        f"{row['kernel']}: parity ratio regressed from {prev['ratio']:.3f} to {row['ratio']:.3f} (allowed +{max_ratio_delta:.3f})"
                    )
        base_latency = {row["functions"]: row for row in baseline.get("compileLatency", [])}
        for row in latency:
            prev = base_latency.get(row["functions"])
            if prev and prev.get("pipelineOverheadMs") is not None:
                if row["pipelineOverheadMs"] > prev["pipelineOverheadMs"] + max_latency_delta_ms:
                    failures.append(
                        f"compile-latency({row['functions']}): pipeline overhead regressed from {prev['pipelineOverheadMs']:.1f}ms to {row['pipelineOverheadMs']:.1f}ms (allowed +{max_latency_delta_ms:.1f}ms)"
                    )
    return failures


def main():
    parser = argparse.ArgumentParser(description="Lust benchmark suite")
    parser.add_argument(
        "--check",
        action="store_true",
        help="fail if any kernel output diverges or parity ratio regresses beyond threshold",
    )
    parser.add_argument(
        "--write",
        action="store_true",
        help="update bench/results.json with fresh measurements",
    )
    parser.add_argument(
        "--max-ratio",
        type=float,
        default=2.0,
        help="maximum allowed Lust/Rust runtime ratio in --check mode",
    )
    parser.add_argument(
        "--max-ratio-delta",
        type=float,
        default=0.75,
        help="maximum allowed parity ratio increase over bench/results.json in --check mode",
    )
    parser.add_argument(
        "--max-latency-delta-ms",
        type=float,
        default=75.0,
        help="maximum allowed compile-latency pipeline overhead increase (ms) over bench/results.json in --check mode",
    )
    args = parser.parse_args()

    print("building lust release binary...")
    lust = build_lust()
    baseline_path = REPO / "bench" / "results.json"
    with tempfile.TemporaryDirectory() as tmp:
        workdir = Path(tmp)
        print("runtime parity (release, best of 5, process wall time):")
        parity = runtime_parity(lust, workdir)
        print(f"  {'kernel':<12} {'lust':>12} {'rust':>10} {'ratio':>8}  outputs")
        for row in parity:
            agree = "agree" if row["outputsAgree"] else "MISMATCH"
            print(f"  {row['kernel']:<12} {row['lustMs']:>10.2f}ms {row['rustMs']:>8.2f}ms {row['ratio']:>8.3f}  {agree}")
        print()
        print("compile latency (lust check end-to-end vs rustc-only baseline):")
        latency = compile_latency(lust, workdir)
        print(f"  {'functions':>10} {'lust check':>12} {'rustc only':>12} {'overhead':>12}")
        for row in latency:
            print(f"  {row['functions']:>10} {row['lustCheckMs']:>10.1f}ms {row['rustcBaselineMs']:>10.1f}ms {row['pipelineOverheadMs']:>10.1f}ms")
        out = {
            "schemaVersion": 1,
            "checkEmitMode": "metadata-only (no codegen), matching lust check's rustc invocation",
            "repetitions": REPETITIONS,
            "runtimeParity": parity,
            "compileLatency": latency,
        }
        if args.check:
            failures = check_regressions(
                parity,
                latency,
                baseline_path,
                args.max_ratio,
                args.max_ratio_delta,
                args.max_latency_delta_ms,
            )
            if len(parity) != len(list(KERNELS.glob("*.lust"))):
                failures.append("one or more benchmark kernels failed to build")
            if failures:
                print("\nbenchmark regression check FAILED:")
                for failure in failures:
                    print(f"  - {failure}")
                return 1
            print("\nbenchmark regression check ok")
        if args.write or not args.check:
            baseline_path.write_text(json.dumps(out, indent=2) + "\n")
            print()
            print("wrote bench/results.json")
    return 0

if __name__ == "__main__":
    sys.exit(main())
