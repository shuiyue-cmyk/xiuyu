#!/usr/bin/env python3
"""
Xiuyu (锈语) vs Rust (rustc / cargo) Reproducible Benchmark Suite.

Measures four developer-loop & footprint metrics on identical workloads:
  1. Static check latency:       `xiuyu check` vs `rustc --emit=metadata` vs `cargo check` (cold)
  2. Cold edit-to-run feedback:  `xiuyu run` (MIR) vs `rustc` + run vs `cargo run` (cold)
  3. Standalone binary size:     `xiuyu build --backend c` vs `rustc -O` vs `cargo build --release`
  4. Native runtime parity:      `xiuyu build --backend rust` vs `rustc -O` (fib(38))
  5. Compiler binary footprint:  `xiuyu` standalone vs `rustc` driver + std sysroot libs
"""

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXE_SUFFIX = ".exe" if os.name == "nt" else ""
XIUYU = ROOT / "target" / "release" / f"xiuyu{EXE_SUFFIX}"


def build_env():
    env = os.environ.copy()
    extra = []
    cargo_bin = Path.home() / ".cargo" / "bin"
    if cargo_bin.exists():
        extra.append(str(cargo_bin))
    msys_gcc = Path(r"C:\msys64\ucrt64\bin")
    if msys_gcc.exists():
        extra.append(str(msys_gcc))
    if extra:
        env["PATH"] = os.pathsep.join(extra + [env.get("PATH", "")])
    return env


def time_cmd(cmd, env, cwd=None, runs=7, warmup=1):
    for _ in range(warmup):
        subprocess.run(cmd, env=env, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
    samples = []
    for _ in range(runs):
        t0 = time.perf_counter()
        subprocess.run(cmd, env=env, cwd=cwd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
        samples.append((time.perf_counter() - t0) * 1000.0)
    return round(statistics.median(samples), 1)


def time_fn(fn, runs=5, warmup=1):
    for _ in range(warmup):
        fn()
    samples = []
    for _ in range(runs):
        t0 = time.perf_counter()
        fn()
        samples.append((time.perf_counter() - t0) * 1000.0)
    return round(statistics.median(samples), 1)


def main():
    env = build_env()
    if not XIUYU.exists():
        print("Building release xiuyu binary first...", file=sys.stderr)
        subprocess.run(["cargo", "build", "--release", "-p", "xiuyu-cli", "--bin", "xiuyu"], cwd=ROOT, env=env, check=True)

    rustc_ver = subprocess.check_output(["rustc", "--version"], env=env).decode().strip()
    gcc_ver = subprocess.check_output(["gcc", "--version"], env=env).decode().splitlines()[0].strip()

    with tempfile.TemporaryDirectory() as td:
        td = Path(td)
        xy_sort = ROOT / "examples" / "冒泡排序.xy"
        rs_sort = td / "sort.rs"
        rs_code = subprocess.check_output([str(XIUYU), "转译", str(xy_sort), "--to", "rust"], env=env).decode("utf-8")
        rs_sort.write_text(rs_code, encoding="utf-8")

        # Prepare minimal Cargo crate for realistic cargo check / cargo run / cargo build --release
        crate_dir = td / "bench_crate"
        (crate_dir / "src").mkdir(parents=True)
        (crate_dir / "Cargo.toml").write_text(
            '[package]\nname = "bench_crate"\nversion = "0.1.0"\nedition = "2021"\n',
            encoding="utf-8",
        )
        (crate_dir / "src" / "main.rs").write_text(rs_code, encoding="utf-8")

        # 1. Static Check Latency (ms)
        xiuyu_check_ms = time_cmd([str(XIUYU), "检查", str(xy_sort)], env, runs=9)
        rustc_check_ms = time_cmd(
            ["rustc", "--edition", "2021", "--emit=metadata", "-o", str(td / "sort.rmeta"), str(rs_sort)],
            env,
            runs=7,
        )

        def cargo_check_cold():
            tdir = crate_dir / "target"
            if tdir.exists():
                shutil.rmtree(tdir)
            subprocess.run(["cargo", "check", "--quiet"], cwd=crate_dir, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

        cargo_check_ms = time_fn(cargo_check_cold, runs=5)

        # 2. Cold Edit-to-Run Feedback Loop (ms)
        xiuyu_run_ms = time_cmd([str(XIUYU), "运行", str(xy_sort), "--backend", "mir"], env, runs=9)

        def rustc_edit_run():
            exe = td / f"sort_dev{EXE_SUFFIX}"
            subprocess.run(["rustc", "--edition", "2021", "-o", str(exe), str(rs_sort)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)
            subprocess.run([str(exe)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

        rustc_run_ms = time_fn(rustc_edit_run, runs=5)

        def cargo_run_cold():
            tdir = crate_dir / "target"
            if tdir.exists():
                shutil.rmtree(tdir)
            subprocess.run(["cargo", "run", "--quiet"], cwd=crate_dir, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=True)

        cargo_run_ms = time_fn(cargo_run_cold, runs=5)

        # 3. Standalone Native Binary Size (KB)
        xy_exe = td / f"sort_xy{EXE_SUFFIX}"
        rs_exe = td / f"sort_rs{EXE_SUFFIX}"
        subprocess.run([str(XIUYU), "编译", str(xy_sort), "--backend", "c", "-o", str(xy_exe)], env=env, stdout=subprocess.DEVNULL, check=True)
        subprocess.run(["rustc", "--edition", "2021", "-O", "-o", str(rs_exe), str(rs_sort)], env=env, stdout=subprocess.DEVNULL, check=True)
        subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=crate_dir, env=env, stdout=subprocess.DEVNULL, check=True)
        cargo_exe = crate_dir / "target" / "release" / f"bench_crate{EXE_SUFFIX}"

        xiuyu_bin_kb = round(xy_exe.stat().st_size / 1024.0, 1)
        rustc_bin_kb = round(rs_exe.stat().st_size / 1024.0, 1)
        cargo_bin_kb = round(cargo_exe.stat().st_size / 1024.0, 1)

        # 4. Native Compute Parity: fib(38) via --backend rust vs rustc -O
        fib_xy = td / "fib38.xy"
        fib_xy.write_text(
            '函数 斐波那契(n: 整64) -> 整64 {\n'
            '    如果 n <= 1 { 返回 n; }\n'
            '    返回 斐波那契(n - 1) + 斐波那契(n - 2);\n'
            '}\n'
            '函数 主() {\n'
            '    打印行!("{}", 斐波那契(38));\n'
            '}\n',
            encoding="utf-8",
        )
        fib_rs = td / "fib38.rs"
        fib_rs.write_text(
            'fn fib(n: i64) -> i64 {\n'
            '    if n <= 1 { return n; }\n'
            '    fib(n - 1) + fib(n - 2)\n'
            '}\n'
            'fn main() {\n'
            '    println!("{}", fib(38));\n'
            '}\n',
            encoding="utf-8",
        )
        fib_xy_exe = td / f"fib_xy{EXE_SUFFIX}"
        fib_rs_exe = td / f"fib_rs{EXE_SUFFIX}"
        subprocess.run([str(XIUYU), "编译", str(fib_xy), "--backend", "rust", "-o", str(fib_xy_exe)], env=env, stdout=subprocess.DEVNULL, check=True)
        subprocess.run(["rustc", "--edition", "2021", "-O", "-o", str(fib_rs_exe), str(fib_rs)], env=env, stdout=subprocess.DEVNULL, check=True)
        fib_xy_ms = time_cmd([str(fib_xy_exe)], env, runs=5)
        fib_rs_ms = time_cmd([str(fib_rs_exe)], env, runs=5)

        # 5. Compiler Footprint (MB): xiuyu binary vs rustc driver + LLVM dlls in sysroot/bin
        xiuyu_compiler_mb = round(XIUYU.stat().st_size / (1024.0 * 1024.0), 1)
        sysroot = Path(subprocess.check_output(["rustc", "--print", "sysroot"], env=env).decode().strip())
        rustc_driver_bytes = 0
        for p in (sysroot / "bin").glob("*"):
            if p.is_file() and any(k in p.name.lower() for k in ("rustc", "llvm")):
                rustc_driver_bytes += p.stat().st_size
        if rustc_driver_bytes == 0:
            for p in (sysroot / "lib").glob("*"):
                if p.is_file() and any(k in p.name.lower() for k in ("rustc_driver", "llvm")):
                    rustc_driver_bytes += p.stat().st_size
        rustc_compiler_mb = round(rustc_driver_bytes / (1024.0 * 1024.0), 1)

        data = {
            "env": {
                "os": f"{platform.system()} {platform.release()} ({platform.machine()})",
                "rustc": rustc_ver,
                "gcc": gcc_ver,
            },
            "check_ms": {
                "xiuyu": xiuyu_check_ms,
                "rustc": rustc_check_ms,
                "cargo": cargo_check_ms,
            },
            "edit_run_ms": {
                "xiuyu_mir": xiuyu_run_ms,
                "rustc_run": rustc_run_ms,
                "cargo_run": cargo_run_ms,
            },
            "binary_size_kb": {
                "xiuyu_c99": xiuyu_bin_kb,
                "rustc_opt": rustc_bin_kb,
                "cargo_release": cargo_bin_kb,
            },
            "fib38_ms": {
                "xiuyu_rust_backend": fib_xy_ms,
                "rustc_opt": fib_rs_ms,
            },
            "compiler_footprint_mb": {
                "xiuyu": xiuyu_compiler_mb,
                "rustc_driver_llvm": rustc_compiler_mb,
            },
        }
        print(json.dumps(data, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
