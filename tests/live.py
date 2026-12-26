#!/usr/bin/env python3
"""Live test: every step runs in Logic, in a project this script creates. To run after each Logic update.

    python3 tests/live.py             about 7 minutes; Logic open, screen unlocked, hands off the Mac meanwhile
    python3 tests/live.py --record    also records two seconds (microphone, sound out loud)
    python3 tests/live.py --only bounce,marker

It never touches another project: if one is open with unsaved changes it stops, and before each step it checks that its own
project is the one in front. Files stay in ~/Music/Logic/MCP Live Tests/<date>. No patch or preset is saved.
"""

import argparse
import json
import math
import struct
import subprocess
import sys
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NAME = "Live test"


class Server:
    def __init__(self, binary):
        self.process = subprocess.Popen([binary], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.id = 0
        self.ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}})

    def ask(self, method, params):
        self.id += 1
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}) + "\n")
        self.process.stdin.flush()
        while True:
            line = self.process.stdout.readline()
            if not line:
                sys.exit("the server stopped")
            answer = json.loads(line)
            if answer.get("id") == self.id:
                return answer["result"]

    def call(self, command, /, **params):
        result = self.ask("tools/call", {"name": "logic", "arguments": {"command": command, "params": params}})
        return json.loads(result["content"][0]["text"])


def tone(path, frequency, seconds):
    path.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(44100)
        w.writeframes(b"".join(
            struct.pack("<h", int(6000 * math.sin(2 * math.pi * frequency * i / 44100) * (1 - (i % 22050) / 22050)))
            for i in range(int(44100 * seconds))))


class Live:
    def __init__(self, server, folder, only):
        self.server, self.folder, self.only = server, folder, only
        self.results = []

    def own_project(self):
        opened = self.server.call("app").get("open_projects")
        if opened != [NAME]:
            sys.exit(f"stopped: the open projects are {opened}, not [{NAME!r}]")

    def step(self, name, command, check=None, /, *, needed=False, **params):
        """`check` receives the answer; without it, success and verified must both be true."""
        if self.only and name.split()[0] not in self.only and not needed:
            return {}
        self.own_project()
        started = time.time()
        answer = self.server.call(command, **params)
        try:
            passed = bool(check(answer)) if check else answer.get("success") is True and answer.get("verified") is True
        except (KeyError, IndexError, TypeError, AttributeError) as e:
            passed, answer = False, {**answer, "check": repr(e)}
        self.results.append((name, passed, answer))
        print(f"{'ok  ' if passed else 'FAIL'}  {name}  ({time.time() - started:.1f} s)", flush=True)
        if not passed:
            print("      " + json.dumps(answer, ensure_ascii=False)[:700], flush=True)
            if answer.get("error") == "screen_locked":
                sys.exit("stopped: the screen is locked")
        return answer

    def track(self, name):
        return next(t for t in self.server.call("tracks")["tracks"] if t["name"] == name)

    def strip(self, name):
        return next(s for s in self.server.call("mixer")["strips"] if s["strip"] == name)

    def region(self, track):
        return self.track(track)["regions"][0]


def run(t, record):
    yes = {"confirmed": True}
    files = t.folder / "files"
    tone(files / "tone.wav", 440, 4)
    for n, (stem, f) in enumerate({"Drums": 100, "Bass": 60, "Keys": 660}.items(), 1):
        tone(files / "stems" / f"{n} {stem}.wav", f, 8)

    t.step("compat", "compat", lambda a: a["compatible"])
    t.step("panel", "panel", name="Mixer", on=True, needed=True)
    t.step("tempo", "tempo", bpm=120, needed=True, **yes)

    events = lambda a: [(e["bar"], e["bpm"]) for e in a["after"]]
    t.step("tempo_event create", "tempo_event", lambda a: events(a) == [(1, 120), (9, 130)], action="create", bar=9, bpm=130, **yes)
    t.step("tempo_event set", "tempo_event", lambda a: events(a) == [(1, 120), (9, 128.5)], action="set", bar=9, bpm=128.5, **yes)
    t.step("tempo_event move", "tempo_event", lambda a: events(a) == [(1, 120), (11, 128.5)], action="move", bar=9, to_bar=11, **yes)
    t.step("tempo_event delete", "tempo_event", lambda a: events(a) == [(1, 120)], action="delete", bar=11, **yes)

    # Logic is behind another app most of the time: the first command that needs the keyboard starts from there.
    subprocess.run(["osascript", "-e", 'tell application "Finder" to activate'], check=True)
    t.step("marker create", "marker", action="create", bar=9, name="Verse", **yes)
    t.step("marker rename", "marker", action="rename", name="Verse", to="Chorus", **yes)
    t.step("marker delete", "marker", action="delete", name="Chorus", **yes)

    # Logic gives the text of the rows in view only: more markers than the list shows.
    series = [{"bar": bar} for bar in range(40, 100, 2)]
    t.step("marker long list", "marker", lambda a: a["verified"] and [m["bar"] for m in a["markers"]] == [m["bar"] for m in series], action="create", markers=series, **yes)
    t.step("marker move in a long list", "marker", lambda a: a["verified"] and a["after"].startswith("99 "), action="move", number=30, to_bar=99, **yes)
    t.step("marker delete in a long list", "marker", lambda a: a["verified"] and len(a["markers"]) == 29, action="delete", bar=80, **yes)

    t.step("new_tracks", "new_tracks", type="audio", count=1, needed=True, **yes)
    t.step("goto", "goto", bar=1, needed=True)
    t.step("import_audio", "import_audio", lambda a: a["region"]["start_bar"] == 1, path=str(files / "tone.wav"), tempo="keep", needed=True, **yes)
    t.step("import_stems", "import_stems", lambda a: a["imported"] == 3 and a["complete"], path=str(files / "stems"), bpm=120, bar=5, needed=True, **yes)
    t.step("sequence", "sequence", notes="60,0,300;64,480,300;67,960,300;72,1440,300", bar=3, needed=True, **yes)

    if not t.only or t.only & {"send", "send_level", "output", "fader", "pan"}:
        drums, bass = t.strip("Drums")["track"], t.strip("Bass")["track"]
        t.step("send", "send", lambda a: a["after"].startswith("Bus 3"), track=drums, slot=0, bus=3, **yes)
        t.step("send_level", "send_level", track=drums, slot=0, db=-12, **yes)
        t.step("output to a bus", "output", track=bass, path="Bus > Bus 5", **yes)
        t.step("output back", "output", track=bass, path="Output > Stereo Output", **yes)
        t.step("fader", "fader", track=bass, db=-6, **yes)
        t.step("pan", "pan", track=bass, value=-20, **yes)

    if not t.only or t.only & {"insert", "set", "preset", "preset_menu", "undo"}:
        audio = t.strip("Audio 1")["track"]
        t.step("insert", "insert", track=audio, slot=0, path="Dynamics > Compressor", needed=True, **yes)
        t.step("preset_menu", "preset_menu", lambda a: "Bright Vocal" in a["entries"], track=audio, slot=0, path="04 Voice")
        t.step("preset", "preset", track=audio, slot=0, name="04 Voice > Bright Vocal", **yes)
        t.step("preset of a category", "preset", lambda a: a["error"] == "preset_is_a_category", track=audio, slot=0, name="04 Voice", **yes)
        t.server.call("close", track=audio, slot=0)

    t.step("instrument", "instrument", index=0, name="808 Bass", **yes)
    # Logic opens the instrument's window, which would cover the regions.
    t.server.call("close", window="808 Bass")
    t.step("track_duplicate", "track_duplicate", index=t.track("Keys")["index"], with_content=True, **yes)
    t.step("track_rename", "track_rename", index=t.track("Audio 1")["index"], to="Tone", needed=True, **yes)
    t.step("goto the split", "goto", bar=7)
    t.step("edit split", "edit", lambda a: len(a["appeared"]) == 2, action="split", regions=["1 Drums"], **yes)
    t.step("undo", "undo", steps=1, activate=True, **yes)
    t.step("redo", "redo", steps=1, **yes)
    t.step("region_set", "region_set", region="MIDI Region", param="Transpose", value=2, **yes)
    # With the Mixer open, a small window shows less than one track.
    t.step("panel hides the Mixer", "panel", name="Mixer", on=False, needed=bool(t.only & {"region_move", "region_resize"}))
    t.step("region_move", "region_move", region="MIDI Region", bars=1, **yes)
    t.step("region_resize", "region_resize", region="MIDI Region", edge="end", bars=1, **yes)

    t.step("panel shows the Mixer", "panel", name="Mixer", on=True)

    # Logic says nothing about the points; what counts is that the regions can still be read.
    t.step("automation_points", "automation_points", lambda a: a["success"] and a.get("automation_hidden_again", True), regions=["2 Bass"], points=2, **yes)
    t.step("regions after automation", "tracks", lambda a: any(x["regions"] for x in a["tracks"]) and "regions_hidden" not in a)

    t.step("drummer", "new_tracks", type="session_player", kind="Drummer", count=1, needed=True, **yes)
    if not t.only or "session_player" in t.only:
        drummer = next(r["name"] for x in t.server.call("tracks")["tracks"] for r in x["regions"] if r["name"].startswith("Drummer"))
        t.step("session_player", "session_player", region=drummer, param="Complexity", value=80, **yes)

    t.step("export_midi", "export_midi", lambda a: a["notes"] == 4, region="MIDI Region", path=str(files / "out.mid"), **yes)
    if (files / "out.mid").exists():
        t.step("import_midi", "import_midi", path=str(files / "out.mid"), bar=12, **yes)
    t.step("stem_split", "stem_split", lambda a: len(a["stem_regions"]) >= 4, region="2 Bass", **yes)

    t.step("bounce", "bounce", path=str(t.folder / "bounce.wav"), start_bar=5, end_bar=7, normalize="Off", add_to_project=False, **yes)
    t.step("bounce length", "audio_analyze", lambda a: abs(a["duration_s"] - 4) < 0.01, path=str(t.folder / "bounce.wav"))
    t.step("export_tracks", "export_tracks", lambda a: a["verified"] and a["count"] >= 4, folder=str(t.folder / "export"), file_type="WAVE", timeout_s=180, **yes)

    if record:
        t.step("track for the take", "new_tracks", type="audio", count=1, needed=True, **yes)
        index = next(x["index"] for x in t.server.call("tracks")["tracks"] if x["selected"])
        t.step("goto the take", "goto", bar=20)
        t.step("arm", "arm", track_index=index, on=True, **yes)
        t.step("record start", "record", action="start", **yes)
        time.sleep(4)
        t.step("record stop", "record", lambda a: a["verified"] and a["new_regions"], action="stop")
        t.step("disarm", "arm", track_index=index, on=False, **yes)

    t.step("track_delete", "track_delete", name="Tone", with_regions=True, **yes)
    t.step("save", "project", action="save", **yes)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=str(ROOT / "target/release/logic-mcp-rs"))
    parser.add_argument("--record", action="store_true")
    parser.add_argument("--only", default="", help="names of steps, by their first word, separated by commas")
    options = parser.parse_args()
    server = Server(options.binary)

    health = server.call("health")
    if health.get("screen_locked") or not health["accessibility_permission"] or not health["logic_running"]:
        sys.exit("not ready: " + "; ".join(health["problems"]))
    print(f"Logic {health.get('logic_version')}, {health['macos']}")

    folder = Path.home() / "Music/Logic/MCP Live Tests" / time.strftime("%Y-%m-%d %H.%M.%S")
    folder.mkdir(parents=True)
    created = server.call("project", action="new", type="midi", count=1, name=NAME, **{"in": str(folder)}, confirmed=True)
    if created.get("error") == "logic_dialog_open":
        server.call("dialog", action="press", button="Cancel", confirmed=True)
        sys.exit("stopped: the open project has unsaved changes. Save or close it, then run this again")
    if not created.get("success"):
        sys.exit("the test project was not created: " + json.dumps(created, ensure_ascii=False)[:900])

    t = Live(server, folder, {s.strip() for s in options.only.split(",") if s.strip()})
    run(t, options.record)

    t.own_project()
    closed = server.call("project", action="close", name=NAME, unsaved="save", confirmed=True)
    t.results.append(("close", closed.get("success") is True, closed))
    failed = [name for name, passed, _ in t.results if not passed]
    report = folder / "report.json"
    report.write_text(json.dumps(
        {"logic": health.get("logic_version"), "macos": health["macos"], "server": health["version"], "failed": failed,
         "steps": [{"step": n, "passed": p, "answer": a} for n, p, a in t.results]}, ensure_ascii=False, indent=1))
    print(f"\n{len(t.results) - len(failed)} of {len(t.results)} steps passed" + (f"; failed: {', '.join(failed)}" if failed else ""))
    print(f"report: {report}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
