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

    def test_handoff_intent_persists_if_terminal_receipt_cannot_commit(self):
        # Establish the irreducible crash window without a real OS launch.
        # Only the SQLite durability contract is measured here.
        marker = "Keyboard v6.run#1.1.calculator handoff_intent"
        with self.conn:
            self.conn.execute(AUDIT, (marker,))
        self.conn.executescript("CREATE TRIGGER f BEFORE INSERT ON events WHEN new.kind LIKE '% handoff_complete_window_unverified' BEGIN SELECT RAISE(FAIL,'fixture'); END;")
        with self.assertRaises(sqlite3.IntegrityError), self.conn:
            self.conn.execute(AUDIT, ("Keyboard v6.run#1.1.calculator created_running",))
            self.conn.execute(AUDIT, ("Keyboard v6.run#1 handoff_complete_window_unverified",))
        self.assertEqual(self.conn.execute(JOURNAL).fetchall(), [(marker,)])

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

    def test_reviewed_launcher_fixed_targets_and_no_inherited_arguments(self):
        src = (CORE / "local/utility.rs").read_text(encoding="utf-8").split("#[cfg(test)]")[0]
        compact = "".join(src.split())
        self.assertIn('Self::Notepad=>"notepad.exe"', compact)
        self.assertIn('Self::Calculator=>"calc.exe"', compact)
        self.assertIn('Command::new(system_dir()?.join(app.leaf()))', compact)
        self.assertIn('.current_dir(&dir).env_clear().env("SystemRoot",root).env("WINDIR",root)', compact)
        self.assertIn('OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,', compact)
        self.assertIn('flag.TokenIsElevated==0', compact)
        self.assertEqual(compact.count(".spawn()?"), 1)
        for forbidden in [".arg(", ".args(", "ShellExecute", ".kill(", "TerminateProcess(",
                          "std::env::", "Command::new(app.noun", "powershell", "cmd.exe"]:
            self.assertNotIn(forbidden, src)
        legacy = (CORE / "local/windows.rs").read_text(encoding="utf-8")
        self.assertIn("GetSystemDirectoryW(", legacy)
        self.assertIn("validate_file(&path_root()?", legacy)
        self.assertIn("utility::spawn_once(cmd)", legacy)

    def test_external_intent_precedes_invocation_and_no_identifiers_in_receipt(self):
        compact = "".join(ACTIONS.split())
        routine = compact[compact.index("fnhandoff("):compact.index("fnplan_timer(")]
        self.assertLess(routine.index('rec.record(idx,tag,"handoff_intent")?'), routine.index('launch(app,until)'))
        self.assertEqual(routine.count('launch(app,until)'), 1)
        self.assertLess(routine.index('launch(app,until)'), routine.index('state.code()'))
        self.assertIn('"partial_late"', routine)
        self.assertIn('"handoff_complete_window_unverified"', routine)
        for forbidden in [".id()", ".ticket", "get_program", ".kill(", "spawn_once"]:
            self.assertNotIn(forbidden, routine)

    def test_packaged_candidate_and_archive_identity(self):
        name = "Aurora-portable-V9.1-nvml-receipt.zip"
        for path in ["README.md", ".github/workflows/windows.yml", "scripts/package.ps1", "scripts/qa-ocr-hosted.ps1"]:
            self.assertIn(name, (ROOT / path).read_text(encoding="utf-8"))
        package = (ROOT / "scripts/package.ps1").read_text(encoding="utf-8")
        self.assertIn("docs/ACTIONS_V6.md", package)
        self.assertIn("docs/LOCAL_SDK_V8.md", package)
        self.assertIn("docs/SIWC_HTTP_RECEIPT.md", package)
        self.assertIn("docs/GAME_SESSION_V7.md", package)
        self.assertIn("candidate='V9.1-nvml-receipt'", package)


class LocalSdk(unittest.TestCase):
    def test_fixed_public_mutual_proof_vector_independent_of_rust(self):
        import hmac
        key = bytes.fromhex("00112233445566778899aabbccddeeff")
        transcript = b"AURORA-LOCAL-SDK" + bytes((1,3,1)) + (51001).to_bytes(2,"big") + (51002).to_bytes(2,"big") + bytes([19])*16 + bytes([38])*16
        expected = hmac.digest(key,transcript,"sha256").hex()
        self.assertIn(expected,(CORE/"sdk/loopback/tests.rs").read_text(encoding="utf-8"))
        self.assertNotEqual(expected,hmac.digest(key,transcript[:-1],"sha256").hex())

    def test_foreground_only_closed_transport_and_dependencies(self):
        base = CORE/"sdk/loopback"
        src = {p.stem:p.read_text(encoding="utf-8").split("#[cfg(test)]",1)[0] for p in base.glob("*.rs") if p.stem!="tests"}
        compact = "".join("".join(src.values()).split())
        for marker in ["TcpListener::bind((LOCAL,0))","TcpStream::connect((LOCAL,port))",
                       "Ipv4Addr::LOCALHOST","drop(listener)","hmac::verify(","HMAC_SHA256","ReadConsoleInputW(",
                       "MAX_FRAME:usize=80","MAX_CALLS:u8=16","LEASE_TTL:Duration=Duration::from_secs(120)",
                       "PAIR_TTL:Duration=Duration::from_secs(90)","Notice::Pending(reference)","t==reference"]:
            self.assertIn(marker,compact)
        for not_allowed in ["reqwest", "rusqlite", "std::fs", "std::process::Command", "GetCommandLine", "TcpListener::from_std", "0.0.0.0", "unsafe impl", "SetConsoleMode(", "crate::runtime", "sdk::dispatch", "aurora_intelligence::"]:
            self.assertNotIn(not_allowed," ".join(src.values()))
        self.assertLess(compact.index("state.accept(&frame"),compact.index("Aggregate::capture().await"))
        for role in ["host","client"]:
            bin_dir=ROOT/"apps/aurora/src/bin"
            self.assertIn("loopback::console::"+role,(bin_dir/("aurora-sdk-"+role+".rs")).read_text())
            for main in ["aurora-desktop.rs","aurora-cli.rs"]:
                self.assertNotIn("loopback::console::",(bin_dir/main).read_text(encoding="utf-8"))
        lock = (ROOT/"Cargo.lock").read_text()
        self.assertEqual(lock.count('name = "ring"'),1)
        self.assertEqual(lock.count('name = "zeroize"'),1)


class GameWiring(unittest.TestCase):
    def test_game_data_never_calls_models_or_opens_files(self):
        game = (CORE / "local/game.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        compact = "".join(game.split())
        for forbidden in ("reqwest", "rusqlite", "std::fs", "std::process", "tokio::", "spawn(", "GetWindowText", "OpenProcess(", "GetCommandLine"):
            self.assertNotIn(forbidden, game)
        self.assertIn("constCAP:usize=32;", compact)
        self.assertIn("Duration::from_millis(250)", compact)
        self.assertIn("super::process_summary::own_bytes()", compact)
        self.assertIn("ifsource!=Source::Keyboard", compact)

    def test_nvml_export_allowlist_and_loader_policy(self):
        gpu = (CORE / "local/gpu.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        self.assertEqual(set(re.findall(r'sym!\(\s*"(nvml\w+)"', gpu)), {
            "nvmlInit_v2", "nvmlShutdown", "nvmlDeviceGetCount_v2", "nvmlDeviceGetHandleByIndex_v2",
            "nvmlDeviceGetUtilizationRates", "nvmlDeviceGetMemoryInfo", "nvmlDeviceGetTemperature",
        })
        compact = "".join(gpu.split())
        self.assertEqual(compact.count("LoadLibraryExW("), 1)
        self.assertIn("LOAD_LIBRARY_REQUIRE_SIGNED_TARGET|LOAD_LIBRARY_SEARCH_SYSTEM32", compact)
        self.assertIn("FindActCtxSectionStringW(", compact)
        self.assertIn("GetModuleFileNameW(", compact)
        self.assertIn(".share_mode(1)", compact)
        self.assertIn('sys.join("nvml.dll")', compact)
        self.assertLess(compact.index("ifredirected(&leaf)"), compact.index("LoadLibraryExW("))
        for forbidden in ("reqwest", "rusqlite", "std::process", "tokio::", "spawn(", "var_os(", "set_var(", "OpenProcess(", "GetWindowText", "nvidia-smi", "SetDllDirectory", "LoadLibraryW("):
            self.assertNotIn(forbidden, gpu)

    def test_nvml_refusals_are_closed_and_keep_all_loader_gates(self):
        gpu = (CORE / "local/gpu.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        compact = "".join(gpu.split())
        ordered = ("Point::ApplicationRedirection", "Point::PathAttributes", "Point::FilePin",
                   "Point::FileType", "Point::ActivationRedirection", "Point::PreloadedModule",
                   "LoadLibraryExW(", "Point::SignedLoader", "Point::LoadedPath")
        positions = [compact.index(x) for x in ordered]
        self.assertEqual(positions, sorted(positions))
        for point in ("ExportInit","ExportShutdown","ExportCount","ExportDevice","DriverInit","DeviceCount","DeviceHandle"):
            self.assertIn("Point::"+point, compact)
        self.assertIn("structFault(Point,Note);", compact)
        for marker in ("env::", "nvmlErrorString", "GetCommandLine", ".to_string_lossy()", "GetWindowText"):
            self.assertNotIn(marker, gpu)
        fields = compact[compact.index("letutil=util.map_or"):compact.index("queries:[util,mem,temp")]
        self.assertEqual(fields.count(".map_or(Note::Missing,"), 3)
        self.assertEqual(fields.count(".then_some("), 3)

    def test_device_provider_only_at_explicit_framework_capture(self):
        game = (CORE / "local/game.rs").read_text(encoding="utf-8").split("#[cfg(test)]", 1)[0]
        self.assertEqual(game.count("gpu::capture()"), 1)
        self.assertIn("gpu::capture()", game[game.index("fn capture()"):game.index("fn cpu_between")])
        self.assertEqual("".join(game.split()).count("a.record(now,read())"), 2)
        docs = (ROOT / "docs/GAME_SESSION_V7.md").read_text(encoding="utf-8")
        for marker in ["не бюджет DXGI", "не FPS", "Program Files", "REQUIRE_SIGNED_TARGET", "UNAVAILABLE"]:
            self.assertIn(marker, docs)

    def test_game_buttons_cli_and_dispatch_are_local(self):
        desktop = (ROOT / "apps/aurora/src/bin/aurora-desktop.rs").read_text(encoding="utf-8")
        cli = (ROOT / "apps/aurora/src/bin/aurora-cli.rs").read_text(encoding="utf-8")
        for verb in ["start", "sample", "summary", "status", "stop"]:
            self.assertIn(f'"{verb}"', desktop)
        self.assertIn("mode=ifaurora_core::local::game::is_command(&q){Mode::Local}", "".join(desktop.split()))
        self.assertIn("!io::stdin().is_terminal()", "".join(cli.split()))
        self.assertLess(cli.index("return game_console()"), cli.index("let mut app = Assistant::open()"))
        core = "".join((CORE / "lib.rs").read_text(encoding="utf-8").split())
        self.assertLess(core.index("self.game.command(source,q)"), core.index("self.actions.command("))
        self.assertIn("iflocal::game::is_command(q)||local::actions::is_command(q)",core)


class FixedTransport(unittest.TestCase):
    def sources(self):
        plan=(ROOT/"crates/aurora-intelligence/src/plan.rs").read_text(encoding="utf-8")
        probe=(ROOT/"crates/aurora-intelligence/src/plan/probe.rs").read_text(encoding="utf-8").split("#[cfg(test)]",1)[0]
        core=(CORE/"intelligence.rs").read_text(encoding="utf-8")
        return ["".join(src.split()).replace(",)", ")") for src in (plan,probe,core)]

    def test_strict_chat_and_diagnostic_are_separate(self):
        plan,probe,core=self.sources()
        self.assertIn('ifcode!=200||!meta.is_sse()',plan)
        normal=plan[plan.index("pubasyncfnstream_with_style"):plan.index("asyncfnconsume_stream")]
        self.assertNotIn("probe::",normal)
        self.assertIn("consume_stream(r,emit)",normal)
        self.assertIn("self.prepare_send(choice).await?",core)
        self.assertEqual(core.count("self.prepare_send(choice).await?"),2)
        prepared=core[core.index("asyncfnprepare_send("):core.index("pub(crate)asyncfncheck_fixed_stream")]
        for term in ("self.ready(", "self.check_rev(", "plan::models(", "self.limit(", "m.slug==choice.model"):
            self.assertIn(term,prepared)
        checked=core[core.index("pub(crate)asyncfncheck_fixed_stream"):core.index("pubasyncfnsend_with_style")]
        self.assertIn("e.pauses_plan()",checked)
        self.assertNotIn("history.",checked)
        self.assertIn('if r.url().as_str()!=ENDPOINT'.replace(' ',''),probe)
        self.assertIn('!h.contains_key("x-content-type-options")',probe)

    def test_fixed_probe_has_no_free_text_output_or_retries(self):
        plan,probe,_=self.sources()
        self.assertIn('constPROMPT:&str="Ответьровно:AURORA_QA_OK";',probe)
        self.assertIn("payload(model,PROMPT,&CloudConversation::default(),Personality::default())",probe)
        self.assertEqual(probe.count(".send()"),1)
        for word in ("emit(","println!","eprintln!","remember(","retry(","std::fs","include_bytes!"):
            self.assertNotIn(word,probe)
        self.assertIn('constENDPOINT:&str="https://api.openai.com/v1/responses";',plan)
        self.assertIn("validate(&body.raw,model)",probe)
        self.assertIn('ifframe!=0||state.step!=7',probe)
        self.assertIn("chunks>=MAX_CHUNKS",probe)
        cli=(ROOT/"apps/aurora/src/bin/aurora-cli.rs").read_text(encoding="utf-8")
        self.assertIn('Some("--plan-sse-check")',cli)
        self.assertNotIn("--plan-sse-check",(ROOT/"apps/aurora/src/bin/aurora-desktop.rs").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
