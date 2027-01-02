"""Russian speech preparation and provider-neutral phrase planning."""

import re
from dataclasses import dataclass
from datetime import date

from num2words import num2words
from voice_a import LOOKUP, segments

PRODUCTS = {
    **LOOKUP,
    "aurora": "Аврора",
    "nexora": "Нексора",
    "teachapp": "Тич Эп",
    "minecraft": "Майнкрафт",
    "discord": "Дискорд",
    "nvidia": "Энвидиа",
    "steam": "Стим",
    "gtx": "джи ти икс",
    "rtx": "эр ти икс",
    "intel": "Интел",
    "xeon": "Зион",
    "ram": "оперативная память",
    "мск": "московскому времени",
    "ssd": "эс эс ди",
    "fps": "эф пи эс",
    "stt": "эс ти ти",
    "tts": "ти ти эс",
}
UNITS = {
    k: v.split()
    for k, v in {
        "%": "процент процента процентов",
        "₽": "рубль рубля рублей",
        "$": "доллар доллара долларов",
        "€": "евро евро евро",
        "руб": "рубль рубля рублей",
        "гб": "гигабайт гигабайта гигабайт",
        "мб": "мегабайт мегабайта мегабайт",
        "гц": "герц герца герц",
        "кгц": "килогерц килогерца килогерц",
        "ггц": "гигагерц гигагерца гигагерц",
        "мс": "миллисекунда миллисекунды миллисекунд",
        "км": "километр километра километров",
        "кг": "килограмм килограмма килограммов",
        "вт": "ватт ватта ватт",
    }.items()
}
MONTHS = "января февраля марта апреля мая июня июля августа сентября октября ноября декабря".split()


def number(x, **kw):
    return num2words(int(x), lang="ru", **kw)


def calendar(m):
    day, month, year = map(int, m.groups())
    date(year, month, day)
    return f"{number(day, to='ordinal', gender='n')} {MONTHS[month - 1]} {number(year, to='ordinal', case='g')} года"


def quantity(m):
    raw, decimal, unit = m.groups()
    n = int(raw)
    unit = (unit or "").lower()
    fem = unit == "мс"
    words = number(n, gender="f" if fem or decimal else "m")
    form = (
        2 if 11 <= abs(n) % 100 <= 14 else {1: 0, 2: 1, 3: 1, 4: 1}.get(abs(n) % 10, 2)
    )
    if decimal:
        words += (" целая " if form == 0 else " целых ") + number(decimal, gender="f")
        ending = ["десятых", "сотых", "тысячных"][len(decimal) - 1]
        if decimal.endswith("1") and not decimal.endswith("11"):
            ending = ending[:-2] + "ая"
        words += " " + ending
        form = 1
    return words + (" " + UNITS[unit][form] if unit else "")


def normalize(text, dictionary=None):
    if (
        not isinstance(text, str)
        or len(text.encode()) > 8000
        or re.search(r"[\x00-\x08\x0b-\x1f]", text.replace("\r", ""))
    ):
        raise ValueError("input")
    # Reject control channels even across stream fragments. Never interpret text as SSML.
    if re.search(
        r"(?im)^\s*[/!]\w|<|>|\[\[|\]\]|\{\{|\}\}|\b(?:system|assistant|tool|function|command|developer)\s*:|\x60{3}|\[/?(?:INST|CMD|TOOL|SYSTEM)\b",
        text,
    ):
        raise ValueError("control")
    text = re.sub(
        r"\x60[^\x60]*\x60|https?://\S+",
        " ",
        re.sub(r"!?\[([^\]]+)\]\([^)]*\)", r"\1", text),
    )
    text = re.sub(r"(?m)^\s*(?:[-+*#]+|\d+\.)\s+", "", text)
    d = dict(PRODUCTS)
    if dictionary:
        if not isinstance(dictionary, dict) or len(dictionary) > 128:
            raise ValueError("dictionary")
        for key, value in dictionary.items():
            if not re.fullmatch(r"[\w .-]{1,48}", key) or not re.fullmatch(
                "[а-яА-ЯёЁ +\\-]{1,80}", value
            ):
                raise ValueError("dictionary")
            d[key.casefold()] = value
    text = re.sub(
        r"(?<!\w)(?:"
        + "|".join(map(re.escape, sorted(d, key=len, reverse=True)))
        + r")(?!\w)",
        lambda m: d[m[0].casefold()],
        text,
        flags=re.I,
    )
    if len(text) > 8000:
        raise ValueError("expansion")
    text = re.sub(
        r"\b(ул|д|кв|стр)\.(?=\s|\d)",
        lambda m: {"ул": "улица ", "д": "дом ", "кв": "квартира ", "стр": "строение "}[
            m[1].lower()
        ],
        text,
        flags=re.I,
    )
    text = re.sub(r"\b(\d{1,2})[./](\d{1,2})[./](\d{4})\b", calendar, text)
    text = re.sub(
        r"\b([01]?\d|2[0-3]):([0-5]\d)\b",
        lambda m: (
            number(m[1])
            + " "
            + (
                "ровно"
                if m[2] == "00"
                else ("ноль " if m[2][0] == "0" else "") + number(m[2])
            )
        ),
        text,
    )
    text = re.sub(r"([₽$€])(\d+)", r"\2\1", text)
    text = re.sub(r"(?<=\d)[ \u00a0](?=\d{3}\b)", "", text)
    text = re.sub(
        r"\b(\d{1,12})(?:[.,](\d{1,3}))?(?:[ \t]*("
        + "|".join(map(re.escape, UNITS))
        + r")(?![а-яё]))?",
        quantity,
        text,
        flags=re.I,
    )
    text = re.sub(r"[^а-яА-ЯёЁa-zA-Z+.,!?…:;—\s-]", " ", text)
    text = re.sub(r"\s+([.,!?…:;])", r"\1", " ".join(text.split()))
    if not re.search("[а-яёa-z]", text, re.I) or len(text.encode()) > 8000:
        raise ValueError("no speech or too long")
    return text


# Activation and valence are continuous style cues, not native emotions.
STATES = {
    "нейтральное": (0, 0),
    "дружелюбное": (0.2, 0.6),
    "радостное": (0.7, 0.9),
    "весёлое": (0.9, 0.65),
    "заинтересованное": (0.45, 0.3),
    "удивлённое": (0.85, 0.1),
    "задумчивое": (-0.45, 0),
    "серьёзное": (-0.12, -0.35),
    "сочувствующее": (-0.48, 0.35),
    "обеспокоенное": (0.35, -0.65),
    "грустное": (-0.65, -0.7),
    "уставшее": (-0.85, -0.35),
    "ироничное": (0.12, -0.2),
    "недовольное": (0.23, -0.8),
    "воодушевлённое": (0.62, 0.85),
    "спокойное": (-0.6, 0.25),
}
SCENES = {
    "danger": (0.95, -0.8),
    "damage": (0.6, -0.65),
    "success": (0.7, 0.85),
    "resource": (0.25, 0.55),
    "building": (-0.15, 0.3),
    "chat": (0, 0),
}


@dataclass(frozen=True)
class Profile:
    pace: int = 104
    gap: int = 90
    contour: float = 0
    focus: float = 0
    emotion: str = "нейтральное"
    intensity: float = 0.65
    adaptive: bool = True

    def __post_init__(self):
        if not (
            type(self.pace) == int
            and 85 <= self.pace <= 115
            and type(self.gap) == int
            and 0 <= self.gap <= 450
            and self.emotion in STATES
            and type(self.adaptive) == bool
            and all(
                type(v) in (float, int) and 0 <= v <= 1
                for v in (self.intensity, self.contour, self.focus)
            )
        ):
            raise ValueError("profile")


@dataclass(frozen=True)
class Phrase:
    text: str
    pace: int
    gap_ms: int
    contour: float
    focus: float
    activation: float
    valence: float


class Mood:
    def __init__(self):
        self.a = self.v = 0.0

    def plan(self, text, p, scene="chat"):
        a, v = STATES[p.emotion]
        da, dv = SCENES[scene]
        for s in segments(text):
            warning = bool(re.search(r"\b(опасно|осторожно|берегись|стоп)\b", s, re.I))
            support = bool(re.search("я рядом|не спеши|не переживай", s, re.I))
            self.a = 0.5 * self.a + 0.5 * max(
                -1,
                min(
                    1,
                    p.intensity
                    * (a + da + (0.65 if warning else -0.5 if support else 0)),
                ),
            )
            self.v = 0.5 * self.v + 0.5 * max(
                -1, min(1, p.intensity * (v + dv + (0.45 if support else 0)))
            )
            technical = bool(
                re.search("герц|памят|верси|процессор|байт|процент", s, re.I)
            )
            shift = (
                round(self.a * 7 - 4 * technical - 2 * s.endswith("?") + 2 * warning)
                if p.adaptive
                else 0
            )
            gap = (
                p.gap
                * (
                    1
                    - 0.32 * self.a
                    + 0.18 * s.endswith("?")
                    + 0.5 * s.endswith("…")
                    - 0.25 * warning
                )
                if p.adaptive
                else p.gap
            )
            yield Phrase(
                s,
                max(85, min(115, p.pace + shift)),
                round(gap),
                min(1, p.contour * (1 + 0.35 * self.v)),
                p.focus,
                self.a,
                self.v,
            )


def conversational(mood, text, profile, scene="chat"):
    """V1.1 uses clause meaning to shape successive sentences, never global pitch."""
    from dataclasses import replace

    previous_question = False
    for p in mood.plan(text, profile, scene):
        if not profile.adaptive:
            yield p
            continue
        s = p.text.casefold()
        question = s.endswith("?")
        caution = bool(
            re.search(r"\b(подожди|стоп|осторожно|берегись|опасно|не спеши)\b", s)
        )
        intimate = bool(re.search(r"я рядом|отдохн|устал|не переживай|спокойной", s))
        turn = bool(re.search(r"^(слушай|знаешь|кстати|а ведь|и даже|так,)", s))
        detail = len(s.split()) > 11 or s.count(",") >= 2
        arrival = bool(re.search(r"получилось|успел|готово|нашла", s))
        delta = (
            3 * turn
            + 2 * arrival
            - 3 * caution
            - 2 * intimate
            - 2 * detail
            + int(previous_question and not question)
        )
        hold = (
            1
            + 0.38 * caution
            + 0.24 * intimate
            + 0.14 * detail
            - 0.3 * turn
            - 0.17 * arrival
        )
        if scene == "danger":
            hold *= 0.62
        yield replace(
            p,
            pace=max(85, min(115, p.pace + delta)),
            gap_ms=round(min(550, p.gap_ms * hold)),
            contour=min(
                0.65,
                p.contour * (1 + 0.35 * question + 0.2 * arrival - 0.38 * intimate),
            ),
            focus=min(0.85, p.focus * (0.7 + 0.25 * caution + 0.2 * detail)),
        )
        previous_question = question


@dataclass(frozen=True)
class ExpressivePhrase(Phrase):
    inflection: str
    # Relative semitones at equal intervals over the voiced region.
    melody: tuple


def inflection(text, scene, emotion):
    s = text.casefold().rstrip('»”") ]')
    if scene in ("danger", "damage") or re.search(
        r"\b(осторожно|берегись|уворачивайся|за спиной|отскочи)\b", s
    ):
        return "alert"
    if re.search(r"\b(не переживай|я рядом|спокойной ночи|отдохни|не спеши)\b", s):
        return "comfort"
    if re.search(r"\b(да ладно|серьёзно|не ожидала|ничего себе|неужели)\b", s):
        return "surprise"
    if "?" in s[-2:]:
        if re.match(r"^(?:а |ну |и )?(кто|что|как|зачем|почему|куда|где|когда|чем)\b", s):
            return "open"
        return "question"
    if re.search(r"\b(подожди|кажется|пожалуй|дай подумать)\b", s) or s.endswith("…"):
        return "thinking"
    if scene == "success" or re.search(r"\b(ура|получилось|успели|здорово|отлично)\b", s):
        return "joy"
    if emotion in ("спокойное", "сочувствующее", "уставшее", "грустное"):
        return "comfort"
    if emotion == "удивлённое":
        return "surprise"
    if emotion == "задумчивое":
        return "thinking"
    if emotion in ("радостное", "весёлое", "воодушевлённое"):
        return "joy"
    return "statement"


# Rate adjustment, pause adjustment in ms, additional pitch contour in semitones.
INFLECTIONS = {
    "alert": (4, -32, (.2, 1.45, .25, .65, -.85)),
    "comfort": (-5, 86, (.05, .32, .05, -.45, -.95)),
    "surprise": (-3, 96, (-.35, 1.6, .4, 1.15, -.45)),
    "open": (0, 38, (.3, 1.05, .15, -.15, -.75)),
    "question": (-1, 52, (0, .2, -.3, 1.45, .35)),
    "thinking": (-4, 105, (.15, -.4, -.25, .5, -.2)),
    "joy": (3, 24, (0, 1.25, .35, .95, -.45)),
    "statement": (0, 0, (0, .35, .05, -.1, -.45)),
}


def expressive(mood, text, profile, scene="chat"):
    """Opt-in Baya contour layer. Preserve the conversational preset unchanged."""
    from dataclasses import asdict

    for p in conversational(mood, text, profile, scene):
        if not profile.adaptive or not profile.intensity:
            yield p
            continue
        kind = inflection(p.text, scene, profile.emotion)
        rate, pause, curve = INFLECTIONS[kind]
        amount = profile.intensity
        depth = amount * min(1.0, profile.contour / .32)
        values = asdict(p)
        values["pace"] = max(85, min(115, p.pace + round(rate * amount)))
        if profile.gap:
            values["gap_ms"] = max(0, min(550, p.gap_ms + round(pause * amount)))
        yield ExpressivePhrase(
            **values, inflection=kind, melody=tuple(v * depth for v in curve)
        )


@dataclass(frozen=True)
class LivelyPhrase(ExpressivePhrase):
    # Target region, local pitch lift in semitones, duration stretch.
    pulse: tuple


# Keep the lead-in brisk and give one voiced peak room to unfold.
# Values are additional changes relative to expressive, not a global pitch shift.
PULSES = {
    "alert":     (.30, 1.75, .10, -12),
    "comfort":   (.64, .45, .17, 48),
    "surprise":  (.67, 2.05, .22, 95),
    "open":      (.32, 1.30, .12, 25),
    "question":  (.76, 1.65, .15, 32),
    "thinking":  (.38, .80, .19, 65),
    "joy":       (.45, 1.85, .16, -20),
    "statement": (.52, .85, .09, 8),
}


def lively(mood, text, profile, scene="chat"):
    from dataclasses import asdict

    previous = None
    for p in expressive(mood, text, profile, scene):
        if not isinstance(p, ExpressivePhrase):
            yield p
            continue
        kind = p.inflection
        if kind == "statement" and re.match(r"^(?:\w+,\s*)?привет\b", p.text, re.I):
            kind = "joy"
        target, lift, stretch, rest = PULSES[kind]
        # Give repeated reactions a different landing instead of a second identical rise.
        if previous == kind:
            target = .69 if target < .5 else .35
            lift *= .78
        amount = profile.intensity
        depth = amount * min(1., profile.contour / .32)
        values = asdict(p)
        values["inflection"] = kind
        if profile.gap:
            values["gap_ms"] = min(550, max(0, p.gap_ms + round(amount * rest)))
        values["melody"] = tuple(
            v * 1.35 - depth * (.72 if i == 4 and kind != "question" else .28)
            for i, v in enumerate(p.melody)
        )
        yield LivelyPhrase(**values, pulse=(target, lift * depth, stretch * amount))
        previous = kind
