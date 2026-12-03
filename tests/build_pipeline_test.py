#!/usr/bin/env python3
"""Exercise the real build script with isolated toolchains; no NDK or network."""
import fcntl
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SHELL = sys.argv[1:] or ["sh"]
REAL_ZIP = shutil.which("zip")
assert REAL_ZIP, "zip is required"

TOOL = r"""#!/usr/bin/env python3
import os
from pathlib import Path
import sys
import time

name = Path(sys.argv[0]).name
root = Path(os.environ["BUILD_TEST_ROOT"])
version = os.environ["SWIPEREAPER_BUILD_VERSION"] if name == "cargo" else os.environ["RELEASE_VERSION"]

def gate(kind):
    if os.environ.get("BUILD_TEST_GATE") != kind:
        return
    (root / (kind + ".ready")).touch()
    deadline = time.monotonic() + 20
    while not (root / (kind + ".release")).exists():
        if time.monotonic() >= deadline:
            sys.exit("test gate timed out")
        time.sleep(0.01)

if name == "rustup":
    print("aarch64-linux-android")
elif name == "cargo":
    (root / ("cargo." + version + ".entered")).touch()
    if os.environ.get("BUILD_TEST_FAIL") == "cargo":
        sys.exit(2)
    target = Path(sys.argv[sys.argv.index("--target-dir") + 1])
    output = target / "aarch64-linux-android/release/swipereaperd"
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("swipereaperd " + version + "\n")
elif name == "file":
    gate("file")
    print("ELF 64-bit LSB executable, ARM aarch64, statically linked")
elif name == "rustc":
    if sys.argv[1:] == ["--print", "sysroot"]:
        print(root / "rust")
    else:
        print("rustc isolated-build-test")
elif name == "zip":
    gate("zip")
    if os.environ.get("BUILD_TEST_FAIL") == "zip":
        Path(sys.argv[-2]).write_bytes(b"partial ZIP")
        sys.exit(2)
    os.execv(os.environ["BUILD_TEST_ZIP"], [os.environ["BUILD_TEST_ZIP"], *sys.argv[1:]])
else:
    sys.exit("unexpected tool " + name)
"""


def wait_for(predicate, description, process=None):
    deadline = time.monotonic() + 12
    while not predicate():
        if process is not None and process.poll() is not None:
            raise AssertionError(description + ": build exited early")
        if time.monotonic() >= deadline:
            raise AssertionError(description + ": timed out")
        time.sleep(0.01)


class Fixture:
    def __init__(self, path):
        self.path = path
        self.repo = path / "repo"
        self.repo.mkdir()
        (path / "tmp").mkdir()
        for directory in ("module", "scripts"):
            shutil.copytree(ROOT / directory, self.repo / directory)
        for name in ("build.sh", "LICENSE", "LICENSE-ADDITIONAL_TERMS-zh-CN.md",
                     "LICENSE-ADDITIONAL_TERMS-en.md", "ASSETS_LICENSES.md",
                     "IMPLEMENTATION-GUIDE.zh-en.md"):
            shutil.copy2(ROOT / name, self.repo / name)
        (self.repo / "daemon").mkdir()
        self.ndk = path / "ndk"
        prebuilt = self.ndk / "toolchains/llvm/prebuilt/test-host"
        (prebuilt / "bin").mkdir(parents=True)
        (prebuilt / "sysroot").mkdir()
        (prebuilt / "sysroot/NOTICE").write_text("test Android notice\n")
        (self.ndk / "NOTICE.toolchain").write_text("test NDK notice\n")
        linker = prebuilt / "bin/aarch64-linux-android26-clang"
        linker.write_text("#!/bin/sh\nexit 0\n")
        linker.chmod(0o755)
        notices = path / "rust/share/doc/rust"
        notices.mkdir(parents=True)
        (notices / "COPYRIGHT-library.html").write_text("test Rust notice\n")
        self.bin = path / "bin"
        self.bin.mkdir()
        for name in ("cargo", "rustup", "rustc", "file", "zip"):
            tool = self.bin / name
            tool.write_text(TOOL)
            tool.chmod(0o755)
        self.processes = []
        self.logs = []
        self.count = 0

    def start(self, version="9.9.1", gate="", fail="", daemon_only=False):
        self.count += 1
        log_path = self.path / ("build-" + str(self.count) + ".log")
        log = log_path.open("w")
        self.logs.append(log)
        env = os.environ.copy()
        env.update({
            "PATH": str(self.bin) + os.pathsep + os.environ["PATH"],
            "ANDROID_NDK_HOME": str(self.ndk),
            "TMPDIR": str(self.path / "tmp"),
            "RELEASE_VERSION": version,
            "RELEASE_VERSION_CODE": "",
            "BUILD_DAEMON_ONLY": "1" if daemon_only else "0",
            "BUILD_TEST_ROOT": str(self.path),
            "BUILD_TEST_GATE": gate,
            "BUILD_TEST_FAIL": fail,
            "BUILD_TEST_ZIP": REAL_ZIP,
            # An inherited Cargo setting must not override the explicit target.
            "CARGO_TARGET_DIR": str(self.path / "unrelated-target"),
        })
        process = subprocess.Popen([*SHELL, str(self.repo / "build.sh")],
                                   env=env, stdout=log, stderr=subprocess.STDOUT,
                                   start_new_session=True)
        self.processes.append(process)
        return process, log_path

    def finish(self, process, log_path, ok=True):
        code = process.wait(timeout=15)
        assert (code == 0) == ok, log_path.read_text()
        return code

    def package(self, version="9.9.1"):
        return self.repo / "dist" / ("SwipeReaper-v" + version + ".zip")

    def assert_identity(self, version):
        with zipfile.ZipFile(self.package(version)) as archive:
            assert archive.testzip() is None
            properties = dict(line.split("=", 1) for line in
                              archive.read("module.prop").decode().splitlines() if "=" in line)
            assert properties["version"] == "v" + version, properties
            assert archive.read("bin/swipereaperd").decode() == "swipereaperd v" + version + "\n"
            record = archive.read("licenses/build-toolchains.txt").decode()
            assert "module_version=" + version + "\n" in record
            # Check the actual ZIP, including the separately injected native entry.
            # The isolated compiler above is a fixture; WebUI bytes are real sources.
            for relative in ("index.html", "native-entry.mjs", "app.mjs", "api.mjs",
                             "contract.mjs", "style.css", "vendor/kernelsu.mjs"):
                assert archive.read("webroot/" + relative) == (
                    self.repo / "module/webroot" / relative).read_bytes(), relative
            assert b'src="native-entry.mjs"' in archive.read("webroot/index.html")
            assert not any(name.startswith("public-demo/") for name in archive.namelist())

    def assert_released_and_clean(self):
        with (self.repo / ".build.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        assert not list((self.repo / "dist").glob(".swipereaper-zip.*"))
        assert not list((self.path / "tmp").iterdir()), "staging directories must be cleaned"
        assert not (self.path / "unrelated-target").exists()

    def close(self):
        for process in self.processes:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
                process.wait(timeout=5)
        for log in self.logs:
            log.close()


def main():
    with tempfile.TemporaryDirectory(prefix="swipereaper-build-test-") as temporary:
        fixture = Fixture(Path(temporary))
        try:
            first, first_log = fixture.start(gate="file")
            wait_for(lambda: (fixture.path / "file.ready").exists(), "first binary ready", first)
            second, second_log = fixture.start(version="9.9.2")
            wait_for(lambda: "Waiting for checkout build lock" in second_log.read_text(),
                     "second build reached lock", second)
            with (fixture.repo / ".build.lock").open("a") as lock:
                try:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                except BlockingIOError:
                    pass
                else:
                    raise AssertionError("build must hold its lock while packaging")
            assert second.poll() is None
            assert not (fixture.path / "cargo.v9.9.2.entered").exists()
            # A separate development build may update the ordinary target.
            ordinary = fixture.repo / "daemon/target/aarch64-linux-android/release/swipereaperd"
            ordinary.parent.mkdir(parents=True, exist_ok=True)
            ordinary.write_text("swipereaperd DEVELOPMENT\n")
            (fixture.path / "file.release").touch()
            fixture.finish(first, first_log)
            fixture.finish(second, second_log)
            fixture.assert_identity("9.9.1")
            fixture.assert_identity("9.9.2")
            fixture.assert_released_and_clean()
            print("PASS: concurrent versions and ordinary Cargo output remain isolated")

            original = fixture.package().read_bytes()
            for failure in ("cargo", "zip"):
                process, log_path = fixture.start(fail=failure)
                fixture.finish(process, log_path, ok=False)
                assert fixture.package().read_bytes() == original
                fixture.assert_released_and_clean()
            print("PASS: compiler/compressor failures preserve the complete package")

            for interruption in (signal.SIGHUP, signal.SIGINT, signal.SIGTERM):
                (fixture.path / "zip.ready").unlink(missing_ok=True)
                process, log_path = fixture.start(gate="zip")
                wait_for(lambda: (fixture.path / "zip.ready").exists(), "compressor ready", process)
                assert fixture.package().read_bytes() == original
                os.killpg(process.pid, interruption)
                fixture.finish(process, log_path, ok=False)
                assert fixture.package().read_bytes() == original
                fixture.assert_released_and_clean()
            print("PASS: HUP/INT/TERM preserve the package, clean temporary output, and release the lock")

            backup = fixture.path / "previous-package.zip"
            fixture.package().rename(backup)
            fixture.package().mkdir()
            process, log_path = fixture.start()
            fixture.finish(process, log_path, ok=False)
            assert not list(fixture.package().iterdir()), "must not publish a nested ZIP"
            fixture.package().rmdir()
            fixture.package().symlink_to(backup)
            process, log_path = fixture.start()
            fixture.finish(process, log_path, ok=False)
            assert fixture.package().is_symlink() and backup.read_bytes() == original
            fixture.package().unlink()
            backup.rename(fixture.package())
            fixture.assert_released_and_clean()
            print("PASS: directory/symlink destinations fail without replacing unrelated data")

            process, log_path = fixture.start(version="9.9.3", daemon_only=True)
            fixture.finish(process, log_path)
            assert not fixture.package("9.9.3").exists()
            binary = fixture.repo / "daemon/target/module-build/aarch64-linux-android/release/swipereaperd"
            assert binary.read_text() == "swipereaperd v9.9.3\n"
            fixture.assert_released_and_clean()
            print("PASS: daemon-only builds use the same isolation and release the lock")

            process, log_path = fixture.start()
            fixture.finish(process, log_path)
            fixture.assert_identity("9.9.1")
            fixture.assert_released_and_clean()
            print("PASS: a later successful build publishes a valid replacement")
        finally:
            fixture.close()


if __name__ == "__main__":
    main()
