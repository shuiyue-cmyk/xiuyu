"""Build the Xiuyu compiler twice from Xiuyu and check the C fixed point."""
from hashlib import sha256
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
OUT = Path("target/bootstrap")
SOURCE = Path("bootstrap/主.xy")
EXE = ".exe" if os.name == "nt" else ""
STAGE0 = Path("target/release") / ("xiuyu" + EXE)
STAGE1 = OUT / ("stage1" + EXE)
STAGE2 = OUT / ("stage2" + EXE)


def run(*args, reject=None):
    result = subprocess.run(args, capture_output=True, timeout=180)
    if reject is None and result.returncode == 0:
        return result.stdout
    message = (result.stdout + result.stderr).decode("utf-8", errors="replace")
    if reject and result.returncode == 1 and all(part in message for part in reject):
        return
    raise RuntimeError(f"{args} exited {result.returncode}, expected {reject or 'success'}\n{message}")


def native(compiler, source, output, c_file):
    # Never accept an executable left by an earlier run.
    output.unlink(missing_ok=True)
    c_file.unlink(missing_ok=True)
    run(compiler, "编译", source, "--emit-c", c_file, "-o", output)
    if not output.is_file() or not c_file.stat().st_size:
        raise RuntimeError(f"Missing output for {source}")


def fixed_point():
    subprocess.run(["cargo", "build", "--release", "-p", "xiuyu-cli", "--bin", "xiuyu"],
                   check=True)
    STAGE1.unlink(missing_ok=True)
    run(STAGE0, "编译", SOURCE, "--backend", "c", "-o", STAGE1)
    second = OUT / "stage2.c"
    third = OUT / "stage3.c"
    native(STAGE1, SOURCE, STAGE2, second)
    third.unlink(missing_ok=True)
    run(STAGE2, "编译", SOURCE, "--emit-c", third)
    a, b = second.read_bytes(), third.read_bytes()
    for file, data in [(second, a), (third, b)]:
        print(f"{sha256(data).hexdigest()}  {file} ({len(data)} bytes)")
    if a != b:
        offset = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        raise RuntimeError(f"Bootstrap mismatch at byte {offset}")


def workloads(tmp):
    examples = Path("examples")
    output = tmp / ("example" + EXE)
    for name in ["你好世界", "斐波那契", "冒泡排序", "枚举与模式匹配",
                 "九九乘法表", "全角标点容错", "所有权与借用", "特质与多态"]:
        path = examples / (name + ".xy")
        reference = run(STAGE0, "运行", path)
        native(STAGE2, path, output, tmp / "example.c")
        actual = run(output)
        if not reference or actual != reference:
            raise RuntimeError(f"{path}: expected {reference!r}, got {actual!r}")
        print(f"stdout OK  {path}")

    for name, code, word in [("类型不匹配", "0308", "类型"),
                             ("移动后使用", "0382", "移动"),
                             ("修改不可变变量", "0384", "不可变"),
                             ("借用冲突", "0502", "借用")]:
        path = examples / "errors" / (name + ".xy")
        run(STAGE2, "检查", path, reject=("锈" + code, word))
        print(f"diagnostic OK  {path}  锈{code}")

    # Use the same unrelated filename with no hints in comments.
    path = tmp / "新 输入.xy"
    for code, body in [
        ("0308", '让 可变 数: 整64 = 1; 数 = 字串::从("九");'),
        ("0382", '让 原 = 字串::从("九"); 让 新 = 原; 打印行!("{}", 原);'),
        ("0384", "让 次 = 1; 次 += 2;"),
        ("0502", '让 可变 甲 = 字串::新建(); 合(&甲, &可变 甲);'),
        ("0499", '让 可变 乙 = 字串::新建(); 双(&可变 乙, &可变 乙);'),
        ("0061", "合();"),
        ("0061", "读文件();"),
        ("0596", '让 文 = 字串::新建(); 文.追加("!");'),
        ("0502", '让 可变 文 = 字串::新建(); 让 甲 = &文; 让 乙 = &可变 文; 打印行!("{}", 甲);'),
        ("0202", "不存在();"),
        ("0100", "让 数 = 1 打印行!(数);"),
    ]:
        path.write_text("函数 合(a: &字串, b: &可变 字串) {}\n"
                        "函数 双(a: &可变 字串, b: &可变 字串) {}\n"
                        "函数 主() {" + body + "}", encoding="utf-8")
        for action in ("检查", "编译"):
            run(STAGE2, action, path, reject=("锈" + code,))
    path.write_bytes(b"\xff")
    run(STAGE2, "检查", path, reject=("UTF-8",))
    path.write_text("模块 甲;", encoding="utf-8")
    (tmp / "甲.xy").write_text("模块 乙;", encoding="utf-8")
    (tmp / "乙.xy").write_text("模块 甲;", encoding="utf-8")
    for compiler in (STAGE0, STAGE2):
        run(compiler, "检查", path, reject=("循环引用",))

    # A fresh module, nested comments and two distinct outputs exercise actual recompilation.
    path.write_text('模块 甲; 函数 主() { 打印行!("{}", 求值()); }', encoding="utf-8")
    for number in (6, 19):
        (tmp / "甲.xy").write_text("/* 甲 /* 乙 */ */ 函数 求值() -> 整64 { "
                                    + str(number) + " * 3 + 1 }", encoding="utf-8")
        native(STAGE2, path, output, tmp / "module.c")
        if run(output) != f"{number * 3 + 1}\n".encode():
            raise RuntimeError("Recompiled program did not follow the module change")
    print("Additional diagnostics, cycle detection and module recompilation OK")


def primitives(tmp):
    path = tmp / "io.xy"
    path.write_text('''函数 主() {
    让 参数 = 命令行参数();
    让 可变 文 = 字串::从("锈");
    当 文.字节长() < 220000 { 文.追加("abcdef"); }
    文.推入字节(33);
    断言相等!(文.按字节取(0), 233);
    断言相等!(文.按字节取(-1), -1);
    断言相等!(文.切片(0, 3), 字串::从("锈"));
    断言相等!(文.切片(1, 3), 字串::新建());
    断言相等!(字串转整64(整64转字串(-72)), -72);
    断言!(写文件(参数[1].克隆(), 文.克隆()).是成功());
    断言!(文.等于(读文件(参数[1].克隆()).解包()));
    让 实参 = 向量![参数[3].克隆(), 字串::从("带 空格&符号")];
    退出(调用命令(参数[2].克隆(), 实参));
}''', encoding="utf-8")
    child = tmp / "child.py"
    child.write_text('import sys\nprint("child OK" if sys.argv[1:] == ["带 空格&符号"] else "bad")\n',
                     encoding="utf-8")
    output = tmp / ("io" + EXE)
    for compiler in (STAGE0, STAGE2):
        output.unlink(missing_ok=True)
        if compiler == STAGE0:
            run(compiler, "编译", path, "--backend", "c", "-o", output)
        else:
            native(compiler, path, output, tmp / "io.c")
        if run(output, tmp / "大 文件.txt", sys.executable, child).splitlines() != [b"child OK"]:
            raise RuntimeError(f"{compiler}: process argument mismatch")
    print("UTF-8 file I/O, long strings and child process arguments OK")


def main():
    os.chdir(ROOT)
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    os.environ["CARGO_TARGET_DIR"] = str(ROOT / "target")
    if os.name == "nt":
        for folder in (Path.home() / ".cargo/bin", Path("C:/msys64/ucrt64/bin")):
            if folder.is_dir():
                os.environ["PATH"] = str(folder) + os.pathsep + os.environ["PATH"]
    for tool in ("cargo", "gcc"):
        if not shutil.which(tool):
            raise SystemExit(f"{tool} is required on PATH")
    OUT.mkdir(parents=True, exist_ok=True)
    fixed_point()
    with tempfile.TemporaryDirectory(dir=OUT, prefix="test ") as directory:
        tmp = Path(os.path.relpath(directory, ROOT))
        workloads(tmp)
        primitives(tmp)
    print("Bootstrap verified.")


if __name__ == "__main__":
    main()
