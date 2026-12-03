#!/usr/bin/env python3
"""Check incremental read commands with isolated, deliberately slow backends."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SHELL = sys.argv[1:] or ["sh"]
REAL_TAIL = shutil.which("tail")
assert REAL_TAIL, "tail is required"

TAIL = r"""
tail() {
    for arg do
        case "$arg" in
            "$SWIPEREAPER_STATE/history.tsv"|"$SWIPEREAPER_STATE/swipereaper.log")
                printf '%s\n' "$arg" >> "$CONTROL_TAIL_LOG"
                sleep "$CONTROL_TAIL_DELAY"
                ;;
        esac
    done
    "$CONTROL_REAL_TAIL" "$@"
}
"""

QUERY = r"""#!/bin/sh
printf '%s\n' "$0 $*" >> "$CONTROL_QUERY_LOG"
sleep 0.15
exit 93
"""


class Fixture:
    def __init__(self, path):
        self.path = path
        self.module = path / "module"
        self.state = path / "state"
        self.bin = path / "bin"
        for directory in (self.module / "lib", self.module / "defaults",
                          self.state, self.bin):
            directory.mkdir(parents=True)
        for name in ("control.sh", "lib/common.sh", "defaults/config.conf",
                     "defaults/whitelist.txt", "defaults/blacklist.txt"):
            shutil.copy2(ROOT / "module" / name, self.module / name)
        # A shell function also intercepts BusyBox standalone applets, which
        # may bypass PATH wrappers. The actual control script stays unchanged.
        with (self.module / "lib/common.sh").open("a") as common:
            common.write(TAIL)
        for name in ("config.conf", "whitelist.txt", "blacklist.txt"):
            shutil.copy2(self.module / "defaults" / name, self.state / name)
        (self.state / "whitelist.txt").write_text("com.example.keep\n")
        (self.state / "blacklist.txt").write_text("com.example.stop\n")
        state_data = {
            "startedAt": 1, "stopCount": 500, "skippedCount": 100,
            "taskCount": 200, "lastEventAt": 1000,
            "activeFg": "com.example.active",
            "lastStoppedPkg": "com.example.stop", "lastError": "",
            "protectedLauncher": "com.example.home",
            "protectedImes": ["com.example.ime"],
        }
        # The daemon writes one complete value per line, including arrays.
        (self.state / "state.json").write_text(
            "{\n" + ",\n".join("  " + json.dumps(key) + ": " + json.dumps(value)
                              for key, value in state_data.items()) + "\n}\n"
        )
        self.history = [
            {
                "ts": i, "time": "2026-12-03 11:00:00",
                "pkg": f"com.example.app{i}", "reason": "remove-task",
                "outcome": "stopped", "detail": f'item "{i}" path=activity\\test',
            }
            for i in range(100)
        ]
        (self.state / "history.tsv").write_text("".join(
            "\t".join(str(row[key]) for key in
                      ("ts", "time", "pkg", "reason", "outcome", "detail")) + "\n"
            for row in self.history
        ))
        self.logs = [
            f'WARN item {i}: name="Chat \\ test"\tuser=0\r'
            for i in range(160)
        ]
        (self.state / "swipereaper.log").write_text("\n".join(self.logs) + "\n")
        for name, content in (("pm", QUERY), ("magisk", QUERY)):
            tool = self.bin / name
            tool.write_text(content)
            tool.chmod(0o755)
        self.tail_log = path / "tails.log"
        self.query_log = path / "queries.log"
        self.env = os.environ.copy()
        self.env.update({
            "PATH": str(self.bin) + os.pathsep + os.environ["PATH"],
            "SWIPEREAPER_MODDIR": str(self.module),
            "SWIPEREAPER_STATE": str(self.state),
            "SWIPEREAPER_ALLOW_NONROOT": "1",
            "SWIPEREAPER_PM_CMD": str(self.bin / "pm"),
            "SWIPEREAPER_MAGISK_CMD": str(self.bin / "magisk"),
            "CONTROL_TAIL_LOG": str(self.tail_log),
            "CONTROL_TAIL_DELAY": "0.15",
            "CONTROL_REAL_TAIL": REAL_TAIL,
            "CONTROL_QUERY_LOG": str(self.query_log),
        })

    def run(self, command, *args, ok=True):
        start = time.monotonic()
        result = subprocess.run(
            [*SHELL, str(self.module / "control.sh"), command, *args],
            env=self.env, capture_output=True, text=True, timeout=15,
        )
        elapsed = time.monotonic() - start
        data = json.loads(result.stdout)
        assert data["ok"] is ok, (command, data, result.stderr)
        assert (result.returncode == 0) is ok, (command, result.returncode)
        return data, elapsed

    def tails(self):
        if not self.tail_log.exists():
            return []
        return [Path(line).name for line in self.tail_log.read_text().splitlines()]

    def reset_tails(self):
        self.tail_log.unlink(missing_ok=True)

    def assert_no_queries(self):
        assert not self.query_log.exists(), "read command invoked PM or Magisk"


with tempfile.TemporaryDirectory(prefix="swipereaper-control-latency.") as temp:
    fixture = Fixture(Path(temp))
    full, full_time = fixture.run("status")
    assert fixture.tails() == ["history.tsv", "swipereaper.log"]
    assert full["history"] == fixture.history[-80:]
    assert full["logs"] == [
        line.replace("\t", " ").replace("\r", " ") for line in fixture.logs[-150:]
    ]
    fixture.reset_tails()

    light, light_time = fixture.run("status-lite")
    assert light == {key: value for key, value in full.items()
                     if key not in ("history", "logs")}
    assert fixture.tails() == [], "light status read deferred activity data"
    assert light["daemon"]["stopCount"] == 500
    assert light["daemon"]["protectedImes"] == ["com.example.ime"]
    fixture.assert_no_queries()

    activity, activity_time = fixture.run("activity")
    assert activity == {"ok": True, "history": full["history"], "logs": full["logs"]}
    assert fixture.tails() == ["history.tsv", "swipereaper.log"]
    fixture.assert_no_queries()
    fixture.reset_tails()

    # Invalid policy bytes must fail explicitly, never fabricate a writable baseline.
    for filename, code in (("config.conf", "CONFIG_READ_FAILED"),
                           ("whitelist.txt", "LISTS_READ_FAILED"),
                           ("blacklist.txt", "LISTS_READ_FAILED")):
        source = fixture.state / filename
        original = source.read_bytes()
        source.write_bytes(b"\xff\x00\n")
        for command in ("status", "status-lite", "activity"):
            data, _ = fixture.run(command, ok=False)
            assert data.get("code") == code, (filename, command, data)
            assert "config" not in data and "whitelist" not in data
        source.write_bytes(original)
    assert fixture.tails() == []
    fixture.assert_no_queries()

    # The new commands keep the bridge's exact argument counts.
    for command in ("status-lite", "activity"):
        data, _ = fixture.run(command, "extra", ok=False)
        assert "message" in data
    assert fixture.tails() == []

    # Missing files and symlinks retain the established status semantics.
    for name in ("history.tsv", "swipereaper.log"):
        (fixture.state / name).unlink()
    empty, _ = fixture.run("activity")
    assert empty == {"ok": True, "history": [], "logs": []}
    secret = fixture.path / "private"
    secret.write_text("must not be read\n")
    for name in ("history.tsv", "swipereaper.log"):
        (fixture.state / name).symlink_to(secret)
    hidden, _ = fixture.run("activity")
    assert hidden == empty
    assert fixture.tails() == []
    fixture.assert_no_queries()

    print(
        f"control_latency_test ({' '.join(SHELL)}): passed; "
        f"slow-tail fixture full={full_time:.3f}s, "
        f"light={light_time:.3f}s, activity={activity_time:.3f}s; "
        "light read 0 activity files and all read commands issued 0 PM/Magisk queries"
    )
