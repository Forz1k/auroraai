"""Cross-platform SQLite contract probes. No Windows, model, or user profile.
Run beside the checkout: python3 scripts/qa_actions_v6.py -v.
The SQL below is extracted from production source, not a separately edited copy.
These probes complement, and do not replace, executing the Rust test suite.
"""
import re
import sqlite3
import tempfile
import unittest
from contextlib import closing
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORE = ROOT / "crates/aurora-core/src"
LOCAL = (CORE / "local.rs").read_text(encoding="utf-8")
ACTIONS = (CORE / "local/actions.rs").read_text(encoding="utf-8").split("#[cfg(test)]")[0]
MEMORY = (CORE / "local/memory.rs").read_text(encoding="utf-8")
LIB = (CORE / "lib.rs").read_text(encoding="utf-8")


def sql(source, prefix):
    return re.search(r'"(' + re.escape(prefix) + r'[^"]*)"', source).group(1)


INS = sql(LOCAL, "INSERT INTO reminders(due,body)")
CHECK = sql(ACTIONS, "SELECT count(*) FROM reminders WHERE id=")
AUDIT = sql(LOCAL, "INSERT INTO events(kind)")
TRIM = sql(LOCAL, "DELETE FROM events WHERE id <=")
DUE = sql(LOCAL, "DELETE FROM reminders WHERE due<=")
JOURNAL = sql(ACTIONS, "SELECT kind FROM events WHERE kind LIKE")


def init(conn):
    ddl = re.search(r"CREATE TABLE IF NOT EXISTS reminders\([^;]+;", MEMORY).group()
    conn.executescript(ddl + "CREATE TABLE events(id INTEGER PRIMARY KEY,kind TEXT);")


def write(conn, secs=300):
    ticket = conn.execute(INS, (secs, "Таймер завершён")).fetchone()
    if ticket is None or conn.execute(CHECK, ticket).fetchone() != (1,):
        raise ValueError("refused")
    for event in ["Keyboard v6.run#1.2.timer committed", "Keyboard v6.run#1 complete"]:
        conn.execute(AUDIT, (event,))
        conn.execute(TRIM)
    return ticket


class SqlContract(unittest.TestCase):
    def setUp(self):
        self.conn = sqlite3.connect(":memory:")
        self.addCleanup(self.conn.close)
        init(self.conn)

    def test_correct_readback_and_receipts(self):
        with self.conn:
            ident, due = write(self.conn, 1500)
        self.assertEqual(self.conn.execute(CHECK, (ident, due)).fetchone(), (1,))
        self.assertEqual(self.conn.execute(CHECK, (ident, due + 1)).fetchone(), (0,))
        self.assertEqual(tuple(x[0].split()[-1] for x in self.conn.execute(JOURNAL)), ("complete", "committed"))

    def test_changed_during_insert_rolls_back(self):
        self.conn.executescript("CREATE TRIGGER f AFTER INSERT ON reminders BEGIN UPDATE reminders SET body='different' WHERE id=new.id; END;")
        with self.assertRaises(ValueError), self.conn:
            write(self.conn)
        self.assertEqual(self.conn.execute("SELECT COUNT(*) FROM reminders").fetchone(), (0,))
        self.assertEqual(self.conn.execute(JOURNAL).fetchall(), [])

    def test_failed_final_receipt_rolls_back_both(self):
        self.conn.executescript("CREATE TRIGGER f BEFORE INSERT ON events WHEN new.kind LIKE '% complete' BEGIN SELECT RAISE(FAIL,'fixture'); END;")
        with self.assertRaises(sqlite3.IntegrityError), self.conn:
            write(self.conn)
        self.assertEqual(self.conn.execute("SELECT COUNT(*) FROM reminders").fetchone(), (0,))
        self.assertEqual(self.conn.execute(JOURNAL).fetchall(), [])

    def test_shared_quota_and_journal_bounds(self):
        with self.conn:
            for _ in range(64):
                self.conn.execute(INS, (300, "fixture")).fetchall()
        with self.assertRaises(ValueError), self.conn:
            write(self.conn)
        for i in range(600):
            self.conn.execute(AUDIT, (f"Keyboard v6.run#{i} complete",))
            self.conn.execute(TRIM)
        self.assertEqual(self.conn.execute("SELECT count(*) FROM reminders").fetchone(), (64,))
        self.assertEqual(self.conn.execute("SELECT count(*) FROM events").fetchone(), (500,))
        self.assertEqual(len(self.conn.execute(JOURNAL).fetchall()), 25)

    def test_restart_due_exactly_once_no_background_worker_simulated(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "fixture.db"
            with closing(sqlite3.connect(path)) as c, c:
                init(c)
                write(c)
            with closing(sqlite3.connect(path)) as c, c:
                self.assertEqual(c.execute(DUE).fetchall(), [])
                c.execute("UPDATE reminders SET due=unixepoch()-1")
                self.assertEqual(c.execute(DUE).fetchall(), [("Таймер завершён",)])
                self.assertEqual(c.execute(DUE).fetchall(), [])


class Wiring(unittest.TestCase):
    def test_entry_points_have_no_cloud_dispatch_or_direct_executor_in_ui(self):
        rq = LIB[LIB.index("async fn request"):LIB.index("fn ollama_payload")]
        # Rustfmt may wrap the method chain onto several lines; check the same
        # exact ordered tokens after stripping whitespace, not a string literal.
        rq = re.sub(r"\s+", "", rq)
        self.assertLess(rq.index("self.actions.command"), rq.index("local::handle"))
        self.assertLess(rq.index("self.actions.command"), rq.index("aurora_intelligence::route"))
        ui = (ROOT / "apps/aurora/src/bin/desktop/action_editor.rs").read_text(encoding="utf-8")
        self.assertIn("p.run_command()", ui)
        self.assertNotIn("reqwest", ACTIONS + ui)
        for forbidden in ["std::process::Command", "std::fs", "std::net", "tokio::process", "Tool::Launch", "Tool::Open", "Tool::Media"]:
            self.assertNotIn(forbidden, ACTIONS)
        self.assertIn("!io::stdin().is_terminal()", (ROOT / "apps/aurora/src/bin/aurora-cli.rs").read_text(encoding="utf-8"))

    def test_process_summary_has_a_fixed_nonnominative_windows_api_surface(self):
        src = (CORE / "local/process_summary.rs").read_text(encoding="utf-8").split("#[cfg(test)]")[0]
        self.assertEqual(set(re.findall(r"\b(K32\w+|GetCurrentProcess)\s*\(", src)),
                         {"K32GetPerformanceInfo", "K32GetProcessMemoryInfo", "GetCurrentProcess"})
        for forbidden in ["OpenProcess(", "ReadProcessMemory", "NtQuery", "EnumProcesses",
                          "Command::", "std::fs", "std::net", "reqwest", "pid:", "PathBuf", "loop {"]:
            self.assertNotIn(forbidden, src)
        self.assertIn("info.WorkingSetSize", src)
        self.assertIn("info.PrivateUsage", src)
        self.assertNotIn("info.PagefileUsage", src)
        self.assertIn("checked_mul(", src)

    def test_summary_is_opt_in_and_cannot_run_from_preview(self):
        actions = re.sub(r"\s+", "", ACTIONS)
        preview = actions[actions.index('"preview"=>'):actions.index('"cancel"=>')]
        self.assertNotIn("process_summary::snapshot()", preview)
        self.assertIn("steps(rest,true)?", preview)
        self.assertIn("steps(input,false)?", actions)
        self.assertIn("Step::Timer(_)|Step::ProcessSummary", actions)
        exec_part = actions[actions.index("asyncfnrun<"):actions.index("fnplan_timer(")]
        self.assertEqual(exec_part.count("process_summary::snapshot()"), 1)
        self.assertIn('guard.record(idx,step.kind(),"observed")?', exec_part)
        self.assertNotIn("record(idx,step.kind(),&", exec_part)

    def test_packaged_candidate_and_archive_identity(self):
        name = "Aurora-portable-V6.1-process-summary.zip"
        for path in ["README.md", ".github/workflows/windows.yml", "scripts/package.ps1", "scripts/qa-ocr-hosted.ps1"]:
            self.assertIn(name, (ROOT / path).read_text(encoding="utf-8"))
        self.assertIn("docs/ACTIONS_V6.md", (ROOT / "scripts/package.ps1").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
