"""Exercise the compiled --study-worker process on isolated synthetic data."""
import hashlib
import json
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path


def run(exe):
    exe = Path(exe).resolve(strict=True)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        command = [str(exe), "--study-worker", folder, "--once"]
        for name in ("projects", "conversation"):
            with sqlite3.connect(root / (name + ".sqlite3")) as conn:
                conn.execute("PRAGMA user_version=0")
            conn.close()
        subprocess.run(command, timeout=35, check=True)
        db = sqlite3.connect(root / "conversation.sqlite3")
        try:
            with db:
                db.execute("INSERT INTO desktop_studies(id,project,title) VALUES(1,'P','Trial')")
                body = '{"question":"Trial","datasets":[],"papers":[],"summary":"Synthetic test"}'
                packet = json.dumps([1, "P", 1, "discovery", "example", body], separators=(",", ":"))
                digest = hashlib.sha256(packet.encode()).hexdigest()
                db.execute("INSERT INTO desktop_study_versions(project,study,session,kind,origin,digest,body) "
                           "VALUES('P',1,1,'discovery','example',?,?)", (digest,body))
            # Simulate a second host opening the same database during startup.
            with subprocess.Popen(command) as a, subprocess.Popen(command) as b:
                assert a.wait(timeout=35)==0 and b.wait(timeout=35)==0
            states = db.execute("SELECT kind,body FROM desktop_study_versions ORDER BY id").fetchall()
            assert [r[0] for r in states] == ["discovery", "validation", "briefing"], states
            assert json.loads(states[1][1])["evidence"][0]["digest"] == digest
            assert json.loads(states[-1][1])["through"] == 1
            subprocess.run(command, timeout=35, check=True)
            assert db.execute("SELECT count(*) FROM desktop_study_versions").fetchone()[0] == 3
            assert db.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
            assert not db.execute("PRAGMA foreign_key_check").fetchall()
            assert not db.execute("SELECT 1 FROM desktop_study_tasks").fetchall()
            print("Two headless workers and restart: one plan, one briefing, no network jobs.")
        finally:
            db.close()


if __name__=="__main__":
    run(sys.argv[1])
