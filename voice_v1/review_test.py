"""Accelerated transport and reveal check, no listening scores retained."""

import shutil
import sys

from playwright.sync_api import sync_playwright

with sync_playwright() as pw:
    browser = pw.chromium.launch(
        executable_path=shutil.which("chromium"), args=["--no-sandbox"]
    )
    p = browser.new_page(viewport=dict(width=1160, height=900))
    errors = []
    p.on("pageerror", lambda e: errors.append(str(e)))
    p.goto(sys.argv[1])
    p.screenshot(path="voice_v1/evidence/review.png")
    p.evaluate("audio.defaultPlaybackRate=8")
    for i in range(6):
        assert not p.locator("#done").is_visible()
        assert p.locator("#vote button").first.is_disabled()
        for b in ("#a", "#b"):
            p.click(b)
            p.wait_for_function("audio.ended", timeout=20000)
        p.locator("#vote button").nth(1).click()
    assert p.locator("#done").is_visible() and p.locator("tbody tr").count() == 6
    assert not errors, errors
    with p.expect_download() as save:
        p.click("#export")
    assert save.value.suggested_filename == "Aurora-review.json"
    print(
        "PASS 6 pairs, 12 accelerated plays, hidden until 6 decisions, table and JSON. Automated test only."
    )
    browser.close()
