import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from voice_a import CueCache, Delivery, STYLES, VoiceA, joined_edges, segments, mark_up, spoken_text
import numpy as np


class VoiceAContracts(unittest.TestCase):
    def test_selected_model_pronunciation(self):
        self.assertEqual(spoken_text("Visual Studio Code, Cargo test, ChatGPT, GPU."), "Вижуал Студио Код, карго тест, Чат Джи Пи Ти, джи пи ю.")
        self.assertEqual(spoken_text("myChatGPT и https://github.com/x"), "myChatGPT и https://github.com/x")
        self.assertEqual(spoken_text(r"A.GPU /CPU/log Rusty C:\Rust\bin"), r"A.GPU /CPU/log Rusty C:\Rust\bin")
        self.assertEqual(spoken_text("Этот замок закрыт."), "Этот замок закрыт.") # model handles ambiguity

    def test_quotes_initials_decimals(self):
        self.assertEqual(segments("А. С. Пушкин в г. Москве. «Уже 3.14?!» Да."),
                         ["А. С. Пушкин в г. Москве.", "«Уже 3.14?!»","Да."])

    def test_long_bounds(self):
        self.assertTrue(all(len(x)<=320 for x in segments("маленький тест " * 120)))
        for text in ["", "т"*4200, "а"*321, "раз. "*100, "bad\x00"]:
            with self.subTest(text=text[:5]), self.assertRaises(ValueError):
                segments(text)

    def test_escaped_ssml(self):
        x = mark_up('«Включить <break/> & снова?»', 102)
        self.assertNotIn("<break/>", x)
        self.assertIn("&lt;break/&gt; &amp;", x)
        self.assertFalse(any("pitch" in mark_up("а", p) for p,_ in STYLES.values()))

    def test_styles_and_limits(self):
        self.assertEqual(len(STYLES),7)
        for k in STYLES:
            self.assertTrue(85<=Delivery(k).params()[0]<=115)
            self.assertEqual(Delivery(k, 105).params()[0],105)
        for bad in [Delivery("missing"), Delivery("night", 200),Delivery("night", True)]:
            with self.assertRaises(ValueError): bad.params()

    def test_cache(self):
        c=CueCache(5)
        for t in ["Слушаю.", "Готово.", "личный адрес"]:
            c.put((t,100),b"ab")
        self.assertIsNone(c.get(("личный адрес",100)))
        self.assertEqual(c.get(("Слушаю.",100)),b"ab")
        c.put(("Слушаю.",105),b"cd")
        self.assertIsNone(c.get(("Готово.",100)))
        self.assertEqual(c.size,4)
        c.put(("Слушаю.",105),b"x")
        self.assertEqual(c.size,3)
        c=CueCache(0); c.put(("Слушаю.",100),b"a"); self.assertEqual(c.size,0)

    def test_quiet_boundaries(self):
        x=np.concatenate([np.zeros(9000),np.repeat(80,4000),np.zeros(9000)]).astype("<i2").tobytes()
        self.assertEqual(joined_edges(x,False,False),x)
        self.assertEqual(len(joined_edges(x,True,True)),(4000+2*1440)*2)
        self.assertEqual(joined_edges(x,True,False)[-18000:],x[-18000:])

    def test_no_model_substitution(self):
        try: import torch
        except ImportError: self.skipTest("Test needs installed PyTorch for deserializer guard")
        from voice_a import load_verified
        with tempfile.TemporaryDirectory() as d:
            f=Path(d)/"not-model.pt";f.write_bytes(b"not weights")
            with patch.object(torch.package,"PackageImporter",side_effect=AssertionError("loaded untrusted weights")):
                with self.assertRaisesRegex(ValueError,"Not the accepted"): load_verified(f)

    def test_output_must_be_new(self):
        with tempfile.TemporaryDirectory() as d:
            f=Path(d)/"existing.wav"; f.write_bytes(b"keep")
            r=subprocess.run([sys.executable,str(Path(__file__).with_name("voice_a.py")),
                "--model",str(Path(d)/"unread.pt"),"--out",str(f)],
                input="Тест.".encode(),capture_output=True,timeout=10)
            self.assertNotEqual(r.returncode,0); self.assertEqual(f.read_bytes(),b"keep")
            self.assertIn(b"already exists",r.stderr)

if __name__=="__main__": unittest.main()
