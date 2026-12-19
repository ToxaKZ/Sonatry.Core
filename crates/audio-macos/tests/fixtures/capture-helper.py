#!/usr/bin/python3
"""Synthetic native-protocol fixture. This never accesses audio devices."""
import base64
import json
import os
import struct
import sys


def emit(message):
    print(json.dumps(message), flush=True)


operation = sys.argv[1]
if operation in ("devices", "permission"):
    emit({"devices": [{"id": "synthetic", "name": "Protocol fixture", "isDefault": True}],
          "permission": {"state": "fixture", "canRequest": False, "message": "Synthetic protocol test"}})
    sys.exit(0)

assert operation == "capture"
options = dict(zip(sys.argv[2::2], sys.argv[3::2]))
tracks = []
mode = "normal"
for kind in ("microphone", "system"):
    if "--" + kind + "-track" in options:
        device = options["--" + kind + "-device"]
        tracks.append(options["--" + kind + "-track"])
        if device.startswith("fixture-log:"):
            log = device[len("fixture-log:"):]
        elif device in ("gap", "overrun", "burst", "bad-ready"):
            mode = device
if "log" in locals():
    with open(log, "a", encoding="utf-8") as file:
        file.write(json.dumps({"pid": os.getpid(), "tracks": tracks}) + "\n")

emit({"type": "ready", "sampleRate": 48000 if mode == "bad-ready" else 16000, "channels": 1})
positions = {track: 0 for track in tracks}
sequences = {track: 0 for track in tracks}


def frame(track, count, value):
    emit({"type": "frame", "trackId": track,
          "sequence": 2 if mode == "gap" else sequences[track],
          "positionSamples": positions[track],
          "samples": base64.b64encode(struct.pack("<" + "f" * count, *([value] * count))).decode("ascii")})
    positions[track] += count
    sequences[track] += 1


for track in tracks:
    frame(track, 1600, 0.25)
if mode == "overrun":
    emit({"type": "error", "code": "capture_overrun", "message": "Native capture buffer is full."})
    sys.exit(76)
else:
    for index in range(12 if mode == "burst" else 0):
        for track in tracks:
            frame(track, 1600, 0.25)
    assert sys.stdin.readline().strip() == "stop"
    for track in tracks:
        frame(track, 320, 0.5)
