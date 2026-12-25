#!/usr/bin/env python3
"""Parenthium benchmark suite.

Two measurement families:

1. runtime parity — Parenthium-compiled binaries vs handwritten Rust
   equivalents, release mode, best-of-N process wall time
2. compile latency — end-to-end `pth check` wall time across input sizes,
   with rustc-only baseline on comparable generated Rust for the split

Emits a table and bench/results.json. Not part of verify: benchmarks
measure, they do not gate.
"""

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

def build_pth():
    subprocess.run(["cargo", "build", "--release"], cwd=REPO, capture_output=True, check=True)
    return REPO / "target" / "release" / "parenthium"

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

def runtime_parity(pth, workdir):
    results = []
    for kernel in sorted(KERNELS.glob("*.pth")):
        name = kernel.stem
        rs = kernel.with_suffix(".rs")
        pth_bin = workdir / f"{name}-pth"
        rs_bin = workdir / f"{name}-rs"
        build = run([str(pth), "build", str(kernel), "--release", "--output", str(pth_bin)])
        if build.returncode != 0:
            print(f"  {name}: pth build failed: {build.stderr[:200]}")
            continue
        compile_rs = run(["rustc", "-O", str(rs), "-o", str(rs_bin)])
        if compile_rs.returncode != 0:
            print(f"  {name}: rustc failed: {compile_rs.stderr[:200]}")
            continue
        pth_time = time_best([str(pth_bin)])
        rs_time = time_best([str(rs_bin)])
        # validate outputs agree
        pth_out = run([str(pth_bin)]).stdout
        rs_out = run([str(rs_bin)]).stdout
        agree = pth_out == rs_out
        results.append({
            "kernel": name,
            "parenthiumMs": round(pth_time * 1000, 2),
            "rustMs": round(rs_time * 1000, 2),
            "ratio": round(pth_time / rs_time, 3) if rs_time else None,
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

def compile_latency(pth, workdir):
    results = []
    for size in [10, 100, 500]:
        pth_file = workdir / f"synth{size}.pth"
        rs_file = workdir / f"synth{size}.rs"
        pth_file.write_text(synthetic_program(size))
        rs_file.write_text(synthetic_rust(size))
        check_time = time_best([str(pth), "check", str(pth_file)], repetitions=3, warmup=0)
        # The baseline matches what `pth check` asks of rustc exactly:
        # metadata emission only, no codegen — the difference is the
        # parenthium frontend itself.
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
            "pthCheckMs": round(check_time * 1000, 1),
            "rustcBaselineMs": round(rs_time * 1000, 1),
            "pipelineOverheadMs": round((check_time - rs_time) * 1000, 1),
        })
    return results

def main():
    print("building pth release binary...")
    pth = build_pth()
    with tempfile.TemporaryDirectory() as tmp:
        workdir = Path(tmp)
        print("runtime parity (release, best of 5, process wall time):")
        parity = runtime_parity(pth, workdir)
        print(f"  {'kernel':<12} {'parenthium':>12} {'rust':>10} {'ratio':>8}  outputs")
        for row in parity:
            agree = "agree" if row["outputsAgree"] else "MISMATCH"
            print(f"  {row['kernel']:<12} {row['parenthiumMs']:>10.2f}ms {row['rustMs']:>8.2f}ms {row['ratio']:>8.3f}  {agree}")
        print()
        print("compile latency (pth check end-to-end vs rustc-only baseline):")
        latency = compile_latency(pth, workdir)
        print(f"  {'functions':>10} {'pth check':>12} {'rustc only':>12} {'overhead':>12}")
        for row in latency:
            print(f"  {row['functions']:>10} {row['pthCheckMs']:>10.1f}ms {row['rustcBaselineMs']:>10.1f}ms {row['pipelineOverheadMs']:>10.1f}ms")
        out = {
            "schemaVersion": 1,
            "checkEmitMode": "metadata-only (no codegen), matching pth check's rustc invocation",
            "repetitions": REPETITIONS,
            "runtimeParity": parity,
            "compileLatency": latency,
        }
        (REPO / "bench" / "results.json").write_text(json.dumps(out, indent=2) + "\n")
        print()
        print("wrote bench/results.json")
    return 0

if __name__ == "__main__":
    sys.exit(main())
