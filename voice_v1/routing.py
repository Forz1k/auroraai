"""Bounded local admission and provider selection. Identity changes are explicit."""

import asyncio
import heapq
import itertools
import math
import re
import time
from dataclasses import dataclass, replace

from .speech import Profile

CUES = ("Осторожно!", "Отойди от стены!", "У тебя за спиной моб!")
QUALITY = ("fast", "natural", "balanced", "offline")
RANK = {"high": 0, "normal": 1, "low": 2}


def label(value):
    if type(value) != str or not re.fullmatch(r"[a-zA-Z0-9._:-]{1,64}", value):
        raise ValueError("invalid label")
    return value


@dataclass(frozen=True)
class Request:
    text: str
    profile: Profile
    scene: str
    priority: str
    group: str
    game: str
    source: str
    provider: str
    quality: str
    deadline: float
    submitted: float
    answer: bool = False

    @classmethod
    def make(
        cls,
        text,
        profile,
        scene,
        provider,
        quality,
        *,
        priority=None,
        group="default",
        gameSession="local",
        source="sdk",
        ttlMs=None,
        emotion=None,
    ):
        now = time.perf_counter()
        if priority is None:
            priority = "high" if scene == "danger" else "normal"
        if priority not in RANK:
            raise ValueError("priority")
        if ttlMs is None and scene == "danger":
            ttlMs = 3500
        if ttlMs is not None and (type(ttlMs) != int or not 1 <= ttlMs <= 120000):
            raise ValueError("ttl")
        if emotion is not None:
            profile = replace(profile, emotion=emotion)
        if quality == "fast":
            profile = replace(profile, focus=0, contour=0)
        if provider == "serena":
            profile = Profile(adaptive=False, gap=profile.gap, pace=100)
        return cls(
            text,
            profile,
            scene,
            priority,
            label(group),
            label(gameSession),
            label(source),
            provider,
            quality,
            now + ttlMs / 1000 if ttlMs else math.inf,
            now,
        )

    def meta(self):
        return dict(
            priority=self.priority,
            group=self.group,
            source=self.source,
            gameSession=self.game,
            provider=self.provider,
            quality=self.quality,
        )

    def remaining(self):
        return self.deadline - time.perf_counter()


class Lane:
    """One running native job. Awaiters can leave without creating executor backlog."""

    def __init__(self):
        self.waiters = []
        self.ids = itertools.count()
        self.busy = False

    def advance(self):
        self.busy = False
        while self.waiters:
            _, _, future = heapq.heappop(self.waiters)
            if not future.done():
                self.busy = True
                future.set_result(None)
                return

    async def run(self, pool, fn, arg, priority):
        loop = asyncio.get_running_loop()
        gate = loop.create_future()
        entry = (RANK[priority], next(self.ids), gate)
        heapq.heappush(self.waiters, entry)
        if not self.busy:
            self.advance()
        try:
            await gate
            job = loop.run_in_executor(pool, fn, arg)
        except BaseException:
            if entry in self.waiters:
                self.waiters.remove(entry)
                heapq.heapify(self.waiters)
            elif gate.done() and not gate.cancelled():
                self.advance()
            raise

        def done(f):
            self.advance()
            if not f.cancelled():
                f.exception()

        job.add_done_callback(done)
        return await asyncio.shield(job)


def capabilities(host):
    providers = getattr(host, "voices", {"baya": host.tts})
    return {
        key: dict(
            identity=obj.identity,
            sha=obj.sha,
            nativeStream=False,
            delivery="phrase",
            rateControl=key != "serena",
            psola=key == "baya",
            wordFocus=bool(obj.align),
            emotion="prosody-based" if key != "serena" else "none",
            styleInstructions=False,
            modes=(["natural", "offline"] if key == "serena" else
                   list(QUALITY) + (["expressive", "lively"] if key == "baya" else [])),
        )
        for key, obj in providers.items()
    }
