# Changelog

Older versions: https://github.com/ngosangns/promptscope/releases

## Unreleased

- **Added:** the window works on your other machines. Pick one at the top of the sidebar to read the sessions, the overview figures and every session page there, through your own SSH setup and the `promptscope` installed on it. Nothing is installed, no port is opened, and an unknown host key is refused.

## 0.6.0

- **Added:** Settings → Updates in the window shows the installed version, separate Check for updates and Install update buttons, and an Open release page link. Installing from the app replaces the open `Promptscope.app` as well as the command; quit and reopen Promptscope to use the new version.
- **Fixed:** after an update installed, the window said the old version was newer than the latest release instead of what was installed.
- **Fixed:** the window could start a second update check or install while one was still running.

## 0.5.1

- **Changed:** the window's icons now come from Lucide.
- **Fixed:** `sessions list` put sessions that have no time above the newest ones, so `--limit` could show only those.
- **Fixed:** the window: opening a session stopped the spinner of a running scan or update check, so an install looked finished and could be started again.
- **Fixed:** the window: in Replay, after many sessions the analysis of the selected one could show up empty.
- **Fixed:** `promptscope update` kept old copies of the updater and old backups of other versions, so files stayed behind for every release.
- **Fixed:** the command stopped with a crash on a `--since` longer than the calendar, on a closed pipe, and on a log line with a secret next to non-English text.
- **Fixed:** Kiro CLI sessions showed no reply text for turns without a tool call.
- **Fixed:** a very long session took minutes to fit into the report.
- **Fixed:** the hidden folder a killed `promptscope update` left in `~/Applications` is removed by a later update, after a day.

## 0.5.0

- **Changed:** the window has a new colour palette, built on Radix Colors, in light and dark.
- **Added:** the window lists Qoder sessions (CLI and IDE), like the command does.
- **Added:** the overview and workspace pages show what every request carries before the conversation starts, summed over the sessions in view. The window measures the sessions itself, in the background; the figure was always empty before.
- **Added:** Escape leaves a session and goes back to its list.
- **Changed:** Codex: `AGENTS.md` counts as rules. It was counted as something you typed, and could become the session's title.
- **Fixed:** Codex: recent versions store the base instructions in another form, and they were counted as 0. A forked session showed the id, folder and prompt of the session it came from.
- **Fixed:** Pi and OMP: the prompt size left out the part written to the provider's cache, so a first request of thousands of tokens showed as a few.
- **Fixed:** Claude Code: a session with a subagent could vanish from the live list, and opening it by id could open the subagent. Older logs that hold the subagent's messages inside the session were hidden, or showed the subagent's prompt size.
- **Fixed:** very large, negative or damaged token counts in a log stopped the command or gave wrong totals.
- **Fixed:** the live list (`watch` and the menu bar): a session that an agent wrote to without a pause was never read again; sessions flickered out every minute; a session that stopped stayed "working"; ages were wrong after the Mac slept; old sessions never left; sessions with an old date in their header were missing at first; and a few busy sessions could keep the others waiting.
- **Fixed:** a compressed DSH or Codex log that is being written shows the part that is there, instead of an error. A very large one is read up to a limit, and the report says so.
- **Fixed:** a log with one very long line took very long to read, and a log exactly at the size limit lost its last line.
- **Fixed:** the window did not list uncompressed DSH sessions, lost a session's title and folder after one damaged byte, and did not find Vietnamese text stored in decomposed form.
- **Fixed:** the window showed raw JSON when a session could not be read or an update check failed.
- **Fixed:** `promptscope update` stopped halfway could leave no window app, or no command after `--force`. The old and new app are now exchanged in one step. `install.sh` stopped with Ctrl-C puts the old app back. Two updates at once can no longer end on the older version.
