/**
 * Imported first by every test file, for its side effect: it makes the run hermetic.
 *
 * Left alone, a test that builds `new LightTrack()` reads the developer's LIGHTTRACK_* environment,
 * points its journal at the machine-wide `%TEMP%/lighttrack-spans` (where start-up recovery would
 * claim and delete a live process's breadcrumbs) and posts to whatever listens on 127.0.0.1:8787.
 * `tsx --test` gives each file its own process, so the import has to live in each file.
 */
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** The one switch that is a test-runner instruction, not client configuration. */
export const RECORD_SWITCH = "LIGHTTRACK_UPDATE_FIXTURES";

for (const name of Object.keys(process.env)) {
  if (name.startsWith("LIGHTTRACK_") && name !== RECORD_SWITCH) delete process.env[name];
}

const journalDir = mkdtempSync(join(tmpdir(), "lt-test-journal-"));
process.env.LIGHTTRACK_JOURNAL_DIR = journalDir.split("\\").join("/");
process.env.LIGHTTRACK_URL = "http://127.0.0.1:1";
process.on("exit", () => {
  // Only the directory created above.
  try {
    rmSync(journalDir, { recursive: true, force: true });
  } catch {
    /* best effort */
  }
});
