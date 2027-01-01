"""Client-owned state for local desktop, island and spatial audio integrations."""

import math
import numpy as np
from .mirror import Mirror, PlaybackMirror


def stereo(pcm, position):
    """Client-side simple equal-power pan with distance, coordinates relative to listener."""
    x, y, z = position
    if not all(math.isfinite(v) for v in position):
        raise ValueError("position")
    dist = math.hypot(x, y, z)
    pan = x / max(1, dist)
    levels = np.sqrt([(1 - pan) / 2, (1 + pan) / 2]) / max(1, dist / 3)
    return (np.frombuffer(pcm, "<i2")[:, None] * levels).round().astype("<i2").tobytes()


class Bridge:
    def __init__(self, client):
        self.client = client
        self.face = PlaybackMirror()
        self.terminal = None
        self.listening = False
        self.paused = False
        self.active = {}
        self.partial = ""
        self.level = 0.0
        self.generation = 0

    async def notification(self, text, critical=False):
        await self.client.speak(
            text,
            source="island",
            priority="high" if critical else "normal",
            group="notification",
        )

    async def game_mode(self, enabled):
        await self.client.command("gaming", enabled=enabled)

    async def set_listening(self, on, provider="giga", consent=False):
        if on:
            if consent is not True:
                raise PermissionError("input consent required")
            await self.client.command(
                "listen", consent=True, provider=provider, mode="auto", dialog=False
            )
        else:
            await self.client.command("unlisten")

    async def control(self, command):
        if command not in ("pause", "resume", "cancel"):
            raise ValueError("transport")
        await self.client.command(command)

    def accept(self, e):
        if e["generation"] < self.generation:
            return
        self.generation = e["generation"]
        k = e["event"]
        if k == "stop":
            self.terminal = self.face.stop(self.generation)
            self.active.clear()
            self.paused = False
        elif k == "listening":
            self.listening = e["on"]
            if not self.listening:
                self.level = 0.0
                self.partial = ""
        elif k == "level":
            self.level = e["rms"]
        elif k in ("partial", "final"):
            self.partial = e["text"]
        elif k == "pause":
            self.paused = True
        elif k == "resume":
            self.paused = False
        elif k == "phrase":
            self.active[e["id"]] = e["plan"]
        elif k == "spoken":
            self.active.pop(e["id"], None)

    def mirror(self, ident, pcm, alignment=None, phone_map=None):
        if ident not in self.active:
            raise ValueError("inactive")
        return Mirror(pcm, self.generation, alignment, phone_map)

    @property
    def caption(self):
        return next(iter(self.active.values()), {}).get("text", "")


async def receive(events, bridge=None):
    async for e in events:
        if e["event"] == "error":
            raise RuntimeError(e["code"])
        if bridge:
            bridge.accept(e)
        yield e
