# Changelog

All notable changes to cswap are listed here, newest first. Each version is also on the [GitHub releases page](https://github.com/sidhanthapoddar99/claude-swap-rs/releases).

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.24.0] - 2027-01-02

### Changed
- After a restart of herdr or of the computer, an agent that comes back in a new terminal can be found from its old address: `hc get <old address>` shows the new one as the label `cswap.now`. The agent that started it gets one short note with the old and new addresses, when it is awake itself. Until now all it heard was that its agents had stopped.
- `cswap herdr service status` names cswap's own service, so it is not taken for another one, and says when its log was not written yet.

## [1.23.1] - 2027-01-02

### Fixed
- After a restart of herdr or of the computer, agents come back when their project's folder was moved while they slept. Until now cswap looked only in the old place and left them out with "its folder is gone". It now learns where the folder went from the terminals that stand in it, and uses that for every other agent of the project, its worktrees included. Waking, switching and reopening an agent, and plain terminals, follow a move too.
- An agent whose git worktree was removed comes back in the repository's own folder, and the restore says so.
- Claude Code finds a conversation only from the folder it was held in. When that folder is gone, cswap links the conversation into the new folder's list as it starts Claude, so the conversation goes on there.
- Analytics around New Year: the dates over the token chart leave out their years when they are clear without them, so the note on a partial week keeps its room.

## [1.23.0] - 2026-12-31

### Changed
- In herdr, **Add machine** in the Machines panel opens a larger panel that grows with the window. A click on a machine shows how ssh reaches it, before anything connects: its address, user, port, key file and the lines of your ssh config. Temporary machines have a section of their own, and a machine can be added as a temporary one.

## [1.22.0] - 2026-12-31

### Added
- In herdr, each other machine has an icon in a color. It stands after the agent's icon on every row that runs there, sub-agents too, and on the machine's heading. A machine starts with a random one, which it keeps. Click it in the **Machines** panel to pick another: 80 icons, such as Apple, NVIDIA, ASUS, AWS, Azure, Google Cloud, NAS, home server and laptop, in ten colors, or no icon. A brand's icon can have its original color too.
- In herdr, the bottom bar can show every machine side by side, each with its icon, its agents and its accounts' usage. A click on a machine's rings opens that machine's usage. Turn it on with **All machines in the bottom bar** under Settings › Look.

## [1.21.1] - 2026-12-30

### Fixed
- Analytics and `cswap usage resets` list the first cycle of an account, the one it was added in. It was left out until now, because cswap had seen no reset before it. Its start comes from the week's end that the vendor gives. Past first cycles appear by themselves.

## [1.21.0] - 2026-12-30

### Added
- After you name a new account, cswap asks where you want to sign in: on this device, or remotely with a link you open on another device. This works for Claude Code, Codex, Grok and Antigravity, in the dashboard and in `cswap add`, and also when you sign in to an account again. Over SSH, or on Linux without a desktop, remote is chosen first. `--remote` and `--here` answer the question in advance.

### Fixed
- Analytics and `cswap usage report` credit each Codex request to the account that paid for it. Tokens of Codex's own subagents were counted under "account unknown" when several accounts share a workspace, and a conversation that moved to another account stayed with the first one. Codex logs when the paying account's week ends with every request, and cswap now matches that to its readings of each account. Past days are corrected too: the first read after the update goes through all logs again, which can take half a minute. The total stays the same.
- A forked Codex conversation cannot count its parent's requests again when Codex copies them into the new log with their old times.

## [1.20.1] - 2026-12-29

### Fixed
- The agents list in herdr's sidebar works again with many sub-agents on screen. With a few dozen of them it stopped with "This view could not be re-rendered … interrupted" and kept showing an old list, since 1.18.1. It read every terminal again for each sub-agent's row, which took longer than herdr lets a mod draw; now it reads them once.

Released in [#60](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/60).

## [1.20.0] - 2026-12-27

### Added
- The usage popup in herdr's bottom bar has a refresh button at the end of each account's line. It asks that account's vendor and no other. The popup is a little wider for it.
- `cswap list --json` says when each account was last asked, as `asked_at`.

### Changed
- A refresh of every account no longer waits for the slowest one before it shows anything. cswap already asked all of them at once; now the popup shows each account's numbers as soon as it answers, and `cswap refresh` prints each line then. Antigravity takes about six seconds, because its own program asks Google several things in a row; the others take under one.
- The popup runs on the computer where the herdr app runs: run `cswap update` there too.

Released in [#58](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/58).

## [1.19.0] - 2026-12-27

### Added
- An agent asleep on an account that is signed out, disabled or gone is no longer stuck. Its terminal lists the accounts that can start it; pick one with ↑ ↓ and Enter, and the same conversation goes on there.
- `cswap herdr switch` and **Switch account** in the sidebar's menu work on a sleeping agent, and `cswap herdr info` answers for one.

### Fixed
- A restore or a reopen no longer leaves out an agent whose account cannot start it, when another account can: it comes back asleep and offers the others.
- The list runs on the computer where the herdr app runs: run `cswap update` there too.

Released in [#57](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/57).

## [1.18.4] - 2026-12-27

### Fixed
- A command an agent ran in the background no longer stays in herdr's sidebar as a closed terminal once it ends. A click on such a row opened an empty shell under the agent. The rows left by earlier versions go too, and a restore after a stop of herdr leaves these commands out.
- A closed terminal that never had a tab gets its own name back when it is reopened, not the name of its parent's tab.
- The list runs on the computer where the herdr app runs: run `cswap update` there too.

Released in [#56](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/56).

## [1.18.3] - 2026-12-26

### Changed
- In herdr's bottom bar, a click anywhere from the first usage ring to the last opens the usage popup, the gaps between the rings included.

### Fixed
- In the usage popup, a longer time to the reset, such as `~19h 30m`, no longer wraps into the line below. The popup is a little wider.
- These parts run on the computer where the herdr app runs: run `cswap update` there too.

Released in [#55](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/55).

## [1.18.2] - 2026-12-23

### Changed
- The ✕ on fastgate's window in herdr ends fastgate, as it does for cswap's dashboard, so nothing stays running in the background. fastgate opens again on the page where you left it once it has `fastgate tui --last-page`; until then it opens on its first page. This runs where the herdr app runs: run `cswap update` there too.

Released in [#54](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/54).

## [1.18.1] - 2026-12-21

### Fixed
- An agent in herdr has one name. A rename in the agents list, the tab or the pane header (right-click › Rename) shows everywhere within a moment: the list, the header, the tab bar, the menus and the End dialog. Clearing a name clears it everywhere too, and the agent goes back to its automatic name.
- These parts run on the computer where the herdr app runs: run `cswap update` there too.

Released in [#53](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/53).

## [1.18.0] - 2026-12-21

### Changed
- herdr's bottom bar follows the machine of the space you select, as its left label already did. On another machine, its rings and usage popup show that machine's accounts, and the popup's title names it (`Usage · vps`). The refresh button runs `cswap refresh` there. The agent count counts only that machine's agents. Each machine keeps its last numbers, so switching back shows them at once, then reads again.
- The **cswap** and **fastgate** rows in herdr's sidebar open their dashboard on the selected space's machine, inside your window. The fastgate row shows when fastgate is installed on that machine.
- When the selected machine is off, cannot be reached, has no cswap, or has a cswap too old for the bar, its rings are grey and the popup says why in one line.
- The usage popup and the ring's hover show days and hours from one day up, such as `4d 3h`. Under a day they stay as before, such as `9h 57m`.
- These parts of the bar run on the computer where the herdr app runs. Update cswap there too (`cswap update`), and keep cswap 1.16 or newer on the other machine.

Released in [#52](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/52).

## [1.17.0] - 2026-12-20

### Added
- **Global resets** in Analytics: when each reset was promised, when it came, and how early or late it was, with a summary on top. Press **H** in Analytics to open it, and Enter on a reset for the time of each account. `cswap resets global list` has the same history, in text and in JSON.

### Changed
- A global reset leaves the Resets page as soon as it came on every account cswap can read, instead of three days later. While it came on some accounts only, the page says which ones still wait, and only those use the expected time. One that never came leaves 24 hours after the promised time.
- cswap saves when a reset came on each account, so the history stays after readings or accounts are removed. Removing a global reset removes its history too, and the dashboard says so first. An older cswap reads the file, but drops the saved arrivals when it changes it.
- An account whose login needs renewing does not hold up a global reset. The history shows it as not seen.

### Fixed
- One reset no longer counts for two global resets announced within a day of each other. It goes to the one promised nearest to it.
- A root login that is the same as one of your accounts is not counted twice.

Released in [#51](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/51).

## [1.16.2] - 2026-12-20

### Fixed
- Codex agents show their account again, in herdr's sidebar and everywhere else cswap lists running agents. Recent Codex versions hide how their process was started, which is where cswap read it. cswap now keeps a private note of each launch, and for a Codex that was already running it reads what that Codex's own helper and file locks say. Switching, restarting, sleeping and restoring a Codex agent, and the check that stops you from removing an account in use, work with them again.
- When an agent hides its account and nothing proves it, cswap shows none and does not guess. `cswap remove` then asks you to close that agent first.

Released in [#50](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/50).

## [1.16.1] - 2026-12-19

### Added
- The usage popup above herdr's bottom bar says when cswap last fetched the numbers (`3m ago`), and has a refresh button beside it. A click runs `cswap refresh` once for every enabled, signed-in account, then shows the new numbers. The palette's **Refresh usage** does the same. While it runs, the button spins in every herdr window and more clicks do nothing. If it fails, or fails for some accounts, the popup keeps their last numbers and says so in a line under the header.

### Changed
- herdr's bottom bar asks a vendor only when you click that refresh button or pick **Refresh usage**. Opening the popup, hovering and the read once a minute still only read cswap's files.

Released in [#49](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/49).

## [1.16.0] - 2026-12-19

### Added
- A global reset names the accounts it covers: all of an agent's accounts, or the ones you pick. The **Global resets** box on Resets is always there, shows each covered account with its usage and the vendor's own reset time, and has a **+ Add a global reset** button. An account's menu has **Add a global reset** too, and the command line takes `--account`.
- herdr's bottom bar shows one ring per account after the agent count, filled with how much of its main limit is used, in its agent's colour. An account with no usage, or with old usage, has a dim ring, and its hover says why. A click opens the usage of every account above the bar: each limit's bar, how much is used and left, and the time to its reset, with `~` when an announced global reset comes first. The palette's **Usage of each account** opens it too. The numbers are cswap's last refresh, read about once a minute; the bar never asks a vendor.
- `cswap --last-page` opens the dashboard on the page and Analytics tab where you last left it.
- `cswap list --json` has `expected_reset` on each limit, beside the vendor's `resets_at`, and each account's agent name (`agent_name`) and colour (`color`).

### Changed
- An announced global reset that comes before a limit's own reset now moves its timer, date, pace marker and estimates on every page, marked `~`. Once its time passes, they go back to the vendor's reset. Account suggestions and the automatic choice still use the vendor's time.
- `cswap usage` and `cswap list --json` include five-hour limits.
- In herdr, the sidebar's **cswap** row opens the dashboard on the page and Analytics tab where you left it, not always on Usage.
- In herdr, the ✕ on the **fastgate** dialog closes it and leaves `fastgate tui` running, so it opens again on the page where you left it. `q` in fastgate still quits it.

### Fixed
- Editing or removing a global reset on Resets no longer loses the selected row.

Released in [#48](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/48).

## [1.15.0] - 2026-12-19

### Added
- An announced global reset can be noted with its approximate time, and shows a countdown on the Resets page and a mark on the % usage chart. Once it happens, it says how early or late it came. Press `g` on Resets, or run `cswap resets global add codex "21/12/2026 18:30" PST`; `list`, `edit` and `remove` manage them. It never changes the pace or the account suggestions.
- **Reset time zones** in Settings lists the zones offered when you add a global reset, beside System, UTC and PST.
- Usage readings record how many spare resets an account holds, so a banked reset can be told from a global one.

### Changed
- Resets are named by their cause: `weekly`, `monthly` or `scheduled` (was `planned`), `banked` for a spare reset you applied (was `restored`), and `global` for an unplanned reset by the vendor (was `early`). Older resets follow their old name, because their readings have no spare count. The JSON keeps `kind` as it was and adds `cause`.
- `cswap --help` and `cswap agent-info` list commands they left out, such as `usage scan` and more of `cswap herdr`.

Released in [#47](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/47).

## [1.14.0] - 2026-12-18

### Added
- Plain terminals are rows in the herdr sidebar like agents: a shell, leaf or a dev server is listed on its own, even beside an agent in a split or with no pane, and can be renamed, pinned, hidden, dragged and reordered. Its right-click menu has **End terminal…**, which asks first when something other than an idle shell runs there, or when terminals started from it would end too. An agent that has not reported its status yet is listed as well.
- A plain terminal that ends in herdr (End terminal…, `exit`, a program that quits) stays in the sidebar as a closed row for a week, and a click opens it again in its folder, with its name and place. Read-only viewers such as leaf, htop and `tail -f` run their command again.
- **On restore** in a plain terminal's right-click menu chooses what comes back after a restart or a reopen: a shell in its folder, its command run again, or nothing. **Don't restore** also keeps herdr from bringing the terminal back after a restart. A command line that looks like it holds a secret is never saved, and the terminal comes back as a shell with a note that says why.
- Plain terminals come back after a reboot or a stop of herdr, with or without a herdr window: each in its folder and its space, and a read-only viewer or a terminal set to re-run has its command typed once at the shell herdr brings back. `cswap herdr restore --plain` does it by hand.

### Changed
- The ✕ on any terminal's pane in herdr now hides it, still running, as it already did for agents. Before, it ended a shell or a program.

### Fixed
- A plain terminal started under an agent in a tab of its own is no longer listed twice, and its right-click menu no longer offers agent-only items.
- The Spaces popup counts every terminal the herdr sidebar lists in a space, plain and hidden ones too, and no longer only agents.
- An agent whose status herdr has but whose program it does not know as an agent gets the peek buttons on its pane header.
- A saved row that is not an agent cswap starts now says so in a restore, instead of "the account … is gone".
- The herdr sidebar's own label repairs now run: clearing an asleep mark left on a running agent, labelling terminals with their saved names, and recording pins. Before, they never started.

Released in [#46](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/46).

## [1.13.5] - 2026-12-18

### Added
- herdr's agents come back after a reboot even when no herdr window opens (Linux). A small login service, set up with the layout, waits for herdr, restores the saved agents asleep and keeps the save current. "Restore agents at login" in Settings › Integrations turns it off, `cswap herdr service status` shows its last restore, and `cswap doctor` says whether it runs.

### Changed
- The herdr window no longer restores agents by itself when cswap's login service runs or has already restored after that start of herdr, so no agent is restored twice.
- The fastgate row in the herdr sidebar shows fastgate's eagle logo instead of a generic shield.

### Fixed
- `cswap codex exec` works again when the Codex start mode is Full access, Read only or Edit workspace. cswap passed `--ask-for-approval`, which `codex exec` rejects, and now passes only the mode's sandbox.

Released in [#45](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/45).

## [1.13.4] - 2026-12-18

### Added
- The herdr sidebar's footer has a fastgate row under cswap when fastgate is installed. It opens `fastgate tui` over the window, with the tests and checks running on this machine. Turn it off with "Show fastgate in the sidebar" in Settings › Integrations.
- Settings has an Integrations tab with a herdr section.
- "Keep pinned agents awake", on by default, keeps an agent pinned in the agents list from being put to sleep by the timer. After herdr stops it comes back awake, still pinned if its terminal is a new one. Sleep in its menu and `cswap herdr sleep` still work on it.
- The Restore agents dialog groups its rows By date (Today, Yesterday, This week, Older) or By space, like the agents list, and remembers your choice. Each row leads with its chat title and one short state, such as "to restore" or "asleep". Agents to restore come first in each group, and agents already running are folded away at the end.
- ✕ on a waiting row in the Restore dialog, or `cswap herdr restore <terminal> --dismiss`, drops an agent you don't want back.
- `cswap herdr restore --json` lists each agent's `title`, `active_at`, `space`, `place`, `there` ("running" or "asleep" when it needs no restore) and `can_wake` (false for a sleeper whose folder is gone). `cswap herdr ls --json` lists a sleeper's `title`.

### Changed
- The four herdr settings moved from the Shell tab to Settings › Integrations. "herdr sleep after" is now "Auto sleep after", with Off, 5, 10 or 30 minutes, or 1, 2, 6 or 24 hours.
- With "Auto sleep after" off, cswap puts no agent to sleep by itself, so a restore or a reopen also brings agents back awake. Agents already asleep stay asleep. "Keep pinned agents awake" then does nothing, so `cswap herdr restore --asleep` brings pinned agents back asleep too.
- A restore keeps going when you close the Restore dialog.

### Fixed
- herdr's automatic save keeps going after herdr was stopped. It used to keep the whole old list while any one agent was not back, so new work went unsaved. Now each agent from before the stop waits in the list beside what runs, until its conversation is back in any terminal or you dismiss it. A save by hand keeps them too, and the footer counts only the agents still to restore.
- The automatic restore after a stop tries an agent that didn't come back again after 2 minutes and after 10 more, then leaves it to the Restore dialog, which says why. One failed try used to end it for the whole list. It starts only the agents that ended with the stop, not ones you closed since.
- Restore keeps failed and skipped conversations with their reasons, recognises conversations that moved, and checks that a sleeper stays up. At startup it waits for the PATH check and retries a failed launch up to twice.
- Opening the dashboard no longer opens the Antigravity sign-in page in the browser. With a missing or dead Antigravity login, the usage check ran `agy`, which signed in through the browser by itself at every refresh. cswap now runs the agents it starts on its own (usage, model lists, version checks) with no terminal and no browser, and the account shows "sign in needed". Only signing in yourself opens the browser.
- A sleeping agent in the herdr agents list keeps the conversation title it showed while awake, such as "Internet lagging and slow", instead of plain "Claude Code". The title comes from the conversation (Claude's own, one set with `/rename`, or a Codex thread's name) and goes on the terminal, so another computer's list sees it too. A Claude conversation with no title shows its first prompt, cut short. Agents already asleep get their title without waking.
- A very long conversation with no title no longer slows `cswap herdr ls` and the restore list. Only its last 16 MB are searched for a title.
- A program an agent leaves running can no longer hang cswap's usage or model checks. On Windows, a timed-out check now ends the whole process tree.

Released in [#43](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/43).

## [1.13.3] - 2026-12-16

### Added
- Accounts can be disabled, and hidden from chosen pages. `v` on an account, or "Enable and show in tabs…" in its menu, opens a dialog with "Enable account" and "Show in tabs" (Overview, Analytics, Usage and Resets). Space or Enter toggles a box, and it saves at once. Everything is on by default.
- The Accounts page shows the same table for the picked account in an "Enable and show" card above Details, when there is room.
- New commands: `cswap disable <account>`, `cswap enable <account>`, `cswap hide <account> <pages…|all>` and `cswap show <account> <pages…|all>`.
- `cswap list` says which accounts are disabled and which pages leave one out. `cswap list --json` and `cswap root --json` have `enabled` and `hidden_in`.
- Claude Code has a new start mode, "Auto, bypass on Shift+Tab". It starts in Auto, where a model reviews each tool call, and adds bypass permissions to the Shift+Tab cycle (`--permission-mode auto --allow-dangerously-skip-permissions`), like "Manual, bypass on Shift+Tab" does for Manual.

### Changed
- A disabled account is never picked by itself: not as the default, not by `--cswap=auto` or a list such as `--cswap=a,b,c`, and not by a herdr switch or a resumed conversation's owner. A launch that names it is refused and says how to enable it.
- Disabling the default moves the default to the next enabled account, or to the root login when none is left.
- A disabled account's usage is not fetched or sampled in the background, and its history stays. The dashboard lists it on the Accounts page only, dimmed and tagged `disabled`, with its page choices greyed and kept.
- Agents already running on a disabled account keep running, but nothing starts on it again. A herdr switch or restart to it is refused before the agent stops, a sleeper on it doesn't wake, and a running agent on it isn't put to sleep.
- `cswap herdr restore` and `reopen` skip a disabled account's agents with a one-line note and keep them saved, so enabling the account brings them back.
- Health, its badge, Overview's Attention tile, `cswap doctor`, the Instructions page and `cswap instructions` leave disabled accounts out.
- `cswap usage`, `cswap resets`, `cswap usage resets`, `cswap sync`, `cswap suggest`, the launch pickers, `cswap herdr menu` and a conversation's owner in `cswap herdr info` leave disabled accounts out unless one is named. `cswap usage report` leaves out a disabled account's tokens, as Analytics does.
- An account hidden from a page is left out of that page's list and totals, and the page says how many it left out, such as `Usage · 2 hidden`. Its usage is still fetched. "Show in tabs" turns every page on or off, and shows `[-]` when only some are on.
- Use next on Overview offers only accounts Overview shows. Overview and Resets say so when they leave every account out.
- A default found on a disabled account (from an older cswap, a copied file or a hand edit) moves to the next enabled account, or to root, the first time cswap reads it, with one line saying so. Disable, enable, hide, show and moves of the default take the same locks, so two at once can't leave the default on a disabled account.
- Account settings keep the fields and page names a newer cswap wrote when this one saves them. An older cswap that saves this account's settings turns the account back on.

### Fixed
- cswap runs its work on a thread with a 16 MB stack. An unoptimised Windows build overflowed the 1 MB main-thread stack, even on `cswap --version`.

Released in [#42](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/42).

## [1.13.2] - 2026-12-14

### Added
- The Tokens tab has a card that splits the filter's tokens by kind: cache read, cache write, new input and output. Each kind shows its tokens, its value at its own price and its share, with reasoning shown under output. A screen with no room for the card keeps the line of counts.
- `g` on the Tokens tab has a new grouping, `kind`, which splits the bars by kind of token in the card's colours.
- The cycle table has a CACHE column: how much of what this computer sent in the cycle came from the cache. On a narrow screen it stays longer than PEAK, $ PER 1%, TOP MODEL and the bar. The Summary tab shows the same share for the filter.
- `cswap usage report` shows the split by kind, as `by_kind` in each JSON total, and the kinds add up to the total.
- `cswap usage resets --json --cache-pct` adds the cache share to each cycle as `cache_pct`. Only that flag makes the command read the agents' logs, so it is as fast as before without it.
- Prices for new models come from [models.dev](https://models.dev) when neither cswap's own prices nor LiteLLM's list has them, among Anthropic, OpenAI, Google and xAI models. Before, such usage had no value until one of the two lists caught up.
- The models.dev search starts in the background as soon as the report or the dashboard meets an unpriced model. While models.dev lacks it, the next searches wait 3, 6, 12 and then 24 hours, and stop after seven days. The download every 7 days can still find it.
- When models.dev can't be read, the known prices stay. The report says so, and when it will try again: after 10 minutes, 30 minutes, 1 hour, then every 3 hours.
- `cswap usage prices` shows the price of each model used on this computer, where it came from and how old it is, and when the next search is for a model with no price. `--refresh` downloads both lists now, `--all` shows every priced model, and `--json` is for programs.
- `cswap usage report` and the Analytics tabs name the models priced from models.dev, as `models_dev_models` in each JSON total.
- Every price change a download brings is logged in `~/.cswap/usage/prices-log.jsonl` with the old and new price. All usage is still valued at the current price, including usage from before a change.

### Changed
- A cell of a bar takes the colour of the part that fills most of it, so a thin part no longer hides a thicker one beside it.

### Fixed
- The Claude models in Antigravity, such as `claude-opus-5-5-high`, get the price of the model without the effort in its name. They had none.

Released in [#41](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/41).

## [1.13.1] - 2026-12-14

### Added
- `cswap usage resets --json` has a new `open_cycles` list: the cycle going on now for each limit, with no `end` and no `ended`. `cycles` still holds closed ones only, each with its `end`. The text lists the open ones last.

### Changed
- An Analytics cycle now runs from one reset to the next, of any kind: planned, early, or a restore that gives usage back within the week. When a week that resets on Friday is given back on Monday, Friday to Monday is one cycle and Monday to Friday the next. Before, the table folded a restore into its week as a count (`planned ↺5`), and GAINED could pass 100%.
- ENDED says which reset ended the cycle: `planned`, `early`, `restored`, or `partial` for one that gave back only part, such as 80% to 40%. A fall of under five points counts as noise in the reading.
- ENDED says `reset` when more than 30 minutes passed between the readings around it and the first one after is over 10%, since all of it may have been given back and some used again. On the chart the crosshair says why, such as `kind not known · no reading for 4.8h`.
- `% usage` on Overview counts restored, partial and unknown resets together under MID-WEEK (the column was RESTORED), and the chart's legend names them all.
- The `cycle` filter is the time since the latest reset of any kind, and so are the tokens and value beside each account, whose percent column is now headed WEEKLY LIMIT. ←→ step over every reset.
- AT RESET, the pace on the % chart and the mark on each account's bar count from the start of the cycle, and after a partial reset from what it left. Before, they counted from the start of the week and read too low once usage was given back.
- After a planned reset, the cycle begins at the reset even when the account stood idle first. Before, it began at the first use. The % chart still shows the weekly limit with its resets marked.
- The pace mark on the bars of Overview, Usage, Accounts, Root and Resets, the limits on the Summary tab, and the `runs out … early` warning (also in `cswap usage`) count from the latest reset of any kind. Before, after usage was given back, the mark stood too far along and the warning could stay away.
- An account that stood idle after a reset counts its pace from the start of the vendor's new week, which begins at the first use. The idle time is in its cycle but not in its pace.
- A limit that would reach 100% within a minute of its reset lasts to it, and is not said to run out.
- The run-out warning waits as long as AT RESET does: a day, or a quarter of the time to the reset when that is under four days, and never under 15 minutes. Before, it waited a twentieth of the limit's whole period.
- `cswap usage resets` cuts its cycles at every kind of reset too, for every limit. Each cycle in the JSON has a new `ended` field with the kind of reset that ended it, in the same words.
- `cswap usage resets` also lists resets within a week, with the kind `restored`, `partial` or `reset` (unknown how much was given back). A planned one is still `scheduled`, and every other field is unchanged. `used_before` and `peak_used` are of the cycle the reset ended.

Released in [#40](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/40).

## [1.13.0] - 2026-12-14

### Added
- One time filter holds for every Analytics tab: `24hr`, `7d`, `30d`, `3mo`, `all` or `cycle`. `24hr` is one day, midnight to midnight, and `←` goes to yesterday. `cycle` is the plan-usage cycle going on now; `r` steps through cycles and a click picks one. Before, the % chart had its own range, and Summary and Activity had none.
- A cycle table stands under the filter on every tab: the plan-usage cycles, newest first, with when each began and ended, how full it got and what this computer used in it. It shows five at a time and scrolls with the wheel. With Overview picked it has every account's cycles.
- A double click on a cycle, or `c` and Enter, filters every tab to it, and the filter names it, such as `cycle · 3–10 Dec`. `←` and `→` go to the cycle before or after, and another filter or Esc leaves it. An account with no cycles on record says so and keeps the dates chosen before.
- Every tab moves back through time with ←→, the mouse wheel over a chart, or a drag. It stops at the oldest data, the bar says when you are not at now, and `End` comes back.
- The % chart has a one-day view with the hours under it.
- Pointing at the % chart, clicking it or moving the crosshair shows the date, time and percent there, and whether it was measured, is an estimate, or is the projected pace.
- `w` counts by day or by week: the averages on Summary, Tokens, Spaces and Activity, and the bars on Tokens. The oldest bar says when it holds less than a week.
- `cswap models [agent]` lists the models each agent can run, read live from the agent on the account `cswap <agent>` would start on. `--latest` gives the newest model of each family (astra, sol, neon, hydrogen, …) with its exact start command, such as `codex --no-daemon -m gpt-6.3-astra` or `agy --model gemini-4-neon-high`. `--json` gives documented fields and `--refresh` skips the ten-minute cache.
- `cswap models` reports a list it can't read as an error for that agent, never replacing it with an old one. It answers at once from lists up to 12 hours old, and a list older than 10 minutes starts one quiet background refresh for the next call. It prints JSON for a program and text for a person; `--json` and `--text` choose.
- `cswap --native <agent> [args…]` runs an agent on its own login, the same as `cswap <agent> --cswap=root [args…]`. `--cswap=native` is a plain word for `--cswap=root`.

### Changed
- The % chart tells readings from gaps without relying on colour: a filled area for readings, a bright dash with nothing under it where there are none, and dots to a `◇` for the pace to the reset. Each reset is an upright under `P` planned, `E` early or `↺` restored, or a number where several fall together. Lines mark 50% and 80%, where the colour turns.
- The crosshair and the picked bar moved to `,` and `.`, or Shift with ←→. On Analytics, `←` no longer goes to the menu, and `Home` and `End` no longer jump to the first and last account. Use `h` or `Esc` for the menu, and `g` and `G` for the accounts (on Tokens, `g` is the grouping).
- Models have short names, such as `Opus 4.5` and `GPT-5.1 Codex`. Two that would read alike keep their full names.
- On a small terminal (84×22) the accounts fold into one line and the cycle table into another, so the tab keeps its room. Amounts are no longer cut at the edge, and the Tokens legend names every model.
- Activity brackets the weeks it counts and puts their dates over the numbers. Names in tables stay beside their numbers on a wide screen.
- A conversation cswap resumes (wake, restore, reopen, account switch) comes back on the model it last used, not the one it started with, so a `/model` switch is no longer undone when the terminal sleeps and wakes.
- Only a launch that named a model changes: its `--model` (or Codex's `-c model=`) takes the model from the agent's own files, which are Claude's transcript, Codex's rollout and Grok's session summary. A launch without one already follows the agent's settings. When the files name no model, the recorded options stay, and `CSWAP_DEBUG=1` says so.
- A Claude alias such as `opus[1m]` stays as written while the model is still an Opus, and a `/model` to "Default" drops the recorded `--model`. Antigravity keeps its options as recorded, and saves keep the launch options.
- The cswap skill and `cswap agent-info` tell agents to take model names from `cswap models --latest --json`, instead of reading `~/.codex/models_cache.json`, which can lag behind the live catalog.
- An account that isn't signed in now starts when a person runs it from a terminal: cswap prints one line, and the agent's own sign-in runs on that account and saves the login there, as `cswap login` does. Run by a program, a script or a herdr wake, the launch still stops, and now names the agent's own login: `cswap --native <agent>`.

Released in [#39](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/39).

## [1.12.8] - 2026-12-13

### Fixed
- Two people in one ChatGPT Business workspace can both be added. cswap used to take the shared workspace ID for the login.
- A Codex login is identified by its person and workspace, and a Claude login by its person and organization, so different logins can be added even when they share a workspace or Claude user. Duplicate checks and shared usage need both IDs to match. Older accounts pick up the new IDs when cswap refreshes their local login.
- The token ledger reads each Codex login as it is signed in now, so a coworker's account in the same workspace no longer takes your rollouts. While any account that sees a rollout has no known workspace, the workspace alone no longer decides who made it.
- A missing or unreadable login file no longer wipes the IDs cswap saved for an account.
- A root login that is signed out, or signed in with an API key, no longer takes another account's usage or pairs with it in the list.
- Resuming a Claude conversation picks the account in the conversation's organization when one person has accounts in two organizations, ahead of an account whose organization cswap hasn't read yet.

Released in [#38](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/38).

## [1.12.7] - 2026-12-13

### Changed
- With Claude folder trust on, cswap trusts the Git repository root when you start in a checkout. A linked worktree uses its main checkout when Git's metadata identifies it. Added folders and folders outside Git can inherit trust from their parent folders.
- The same setting reuses your explicit approvals of external `CLAUDE.md` imports for that repository from your other Claude accounts, including the root login. Each account keeps its own explicit refusals, and the root login's settings are left untouched.

### Fixed
- Pinned agents stay in herdr's Pinned section while asleep and after waking, and you can unpin an agent while it sleeps.

Released in [#37](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/37).

## [1.12.6] - 2026-12-11

A herdr switch or restart takes 2–3 s instead of about 8. Measured on one terminal with Claude Code 2.1.345, a switch where Claude copies the conversation went from 8.4–8.7 s to 2.0–3.1 s, and a restart with no question from 7.8 s to 2.3–2.9 s.

### Added
- `cswap herdr switch --json` and `restart --json` give `timings`: each step and when it ended. `CSWAP_TIMINGS=1` prints them to stderr as they happen.

### Changed
- The launch line no longer waits on `hc send`, which waits 5 s for an agent turn that a shell never starts. cswap watches the launch while the send runs, and stops the send only once the screen showed the line and the agent runs.
- A send whose line was not seen is waited for, so a line herdr still holds back is never typed later. When the screen couldn't be read before the send, the send is waited for. The line is typed again, or given up on, only after the send has ended. A send that hasn't typed its line after 90 s ends the launch with an error.
- A launch counts as running as soon as the kernel or herdr has the agent in front. The kernel sees it 150–450 ms before herdr does. An agent that a wrapper starts as its child is seen through herdr's view, so a switch, restart or wake of Codex, Antigravity or Grok reports it started.
- Keys are as strict as before, or stricter. A key goes in only while herdr has Claude in front, not a shell, and the kernel agrees wherever it can be read. A Claude under a wrapper never gets a key: its question is left to a person, and the launch says the agent is not seen running.
- Every watch reads the screen and herdr's status every 100 ms, and the check before each key reads only the program in front, not every process.
- Claude counts as at its prompt after 0.3 s when the screen shows the live prompt and herdr says idle throughout, once herdr's status has changed since the watch began. Otherwise it is still 1 s.
- The second Ctrl+C that stops an idle Claude comes after 150 ms. Other agents still get 350 ms.

Released in [#36](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/36).

## [1.12.5] - 2026-12-11

### Added
- `cswap herdr info --json` gives the conversation's `owner`: cswap's accounts for it, and whether Claude binds it. Switch and wake JSON give `copied_from`, and their text names the copy's ID.
- The agents list keeps a trace of its work in `~/.cswap/logs/herdr-list.log`, the last 500 lines, and `cswap herdr trace` prints it. It holds each switch request from the menu or dialog, the busy row and its run ID, and each cswap command with its start, when it really started, its exit code and the first line of its stderr, or its timeout.
- The trace notes a click on an account the menu greys out, with the reason, and a selection with nothing to move as `switch.none`. It gives an error's message and where it was thrown, and makes its folder again when it is missing, at most every 30 s.

### Changed
- An agent that needs input shows a yellow "Needs you" pill in place of its status mark, instead of a yellow halo with a dot. This covers top-level, pinned and closed rows and sub-agent rows, including those under a sleeping parent. Errors keep the red "!", and the rail and folded headings keep the halo.
- The pill's row grows to the left, so the time sits just before the pill, and every other row keeps its mark and time where they were. In a narrow sidebar the name gives way first, then the time or the account, and the pill is never cut.
- In a narrow sidebar, rows' account and time columns give way before the name, which keeps a few letters. Sub-agent rows truncate their name too, and the fold arrow keeps its size.

### Fixed
- A switch or restart chosen in the herdr agents list now runs. The list took the request while drawing itself, its first redraw threw ("cx.notify() is not allowed during the render phase"), and the row sat on "switching…" until its deadline. The same held for every request the list takes (sleep, new sub-agent, place, rename, scroll to a space). Each now starts once drawing is done.
- If a switch fails after its row shows "switching…", the row is freed at once, not at its deadline. A switch that fails inside the list says so in a toast, where it used to end without a word.
- The list's cswap commands, and every call the footer and the new-agent flow start, name the view that owns them. Before, a call could go to a popup that was closing and be dropped.
- After a switch, restart, wake, reopen or restore that resumes a Claude conversation, cswap reads the conversation ID Claude runs from its session file, and saves a copy's new ID in place of the old one at once. Before, the save kept the old ID, so the next restore resumed the original on the new account and Claude made another copy.
- A restore, wake or reopen resumes a conversation on the account Claude binds it to when the save names another account. So does a bare `claude --resume <id>` through cswap's shim, unless `--cswap=` names the account, so a script that types it after a reboot no longer makes copies.
- cswap reads a conversation's owner from the `session-owner` records in its transcript and matches it to the Claude account ID kept in each account's settings, never opening a login file. Claude binds only records with `via`, so a conversation without one stays on the account the save names.
- A restore watches for Claude's account question and answers it, as a switch does, unless Claude binds the conversation to the account it starts on.
- Claude Code 2.1.345 writes the conversation's title into the rule above its prompt (`──── Fix the deploy (Branch) ─`), which cswap didn't take for Claude's prompt, so after every copy it waited 8 s and reported no copy. A rule with a title now counts, so a switch with a copy takes about 8 s, not 14.
- Claude's session file has the last word: when Claude runs another conversation than the one it resumed, cswap reports the copy and saves the new ID, whatever the screen showed. A restore of named terminals saves it too, and a restore or reopen that watched for the question no longer waits on its own lock.
- cswap writes down only a conversation the agent's own files named. A launch whose files name none yet (Grok and Antigravity at start, or Claude just after a copy) leaves the save as it was, never with an empty conversation.
- A restore no longer writes the save while it runs. A full restore saves the conversation each agent runs now, and the save before stays the list it restored from. A restore of named terminals, or from the save before, replaces only the entries of the agents that came back and keeps the save's time. Before, it could leave an agent on an account it no longer ran on, which kept automatic saves from writing.
- Only a launch that names no account gives way to the conversation's owner: the default, or an automatic start from the settings. `--cswap=` (`auto` too), the picker and a `CSWAP_CLAUDE` pin are kept.
- The owner check reads who the agent's Claude login is signed in as now, as every cswap command does, in the PATH shim and in a waking sleeper too. Before, those two used what cswap stored at its last refresh.
- A closed Claude agent reopened as Claude's copy leaves the closed list, and the original isn't offered again. `cswap herdr reopen --json` reports it by the original conversation's key.

Released in [#35](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/35).

## [1.12.4] - 2026-12-10

### Fixed
- A switch or restart confirmed in the "Switch anyway" dialog (sub-agents at work, or a new conversation) now runs. Before, herdr dropped the answer as the dialog closed, and the row sat on "switching…" until its deadline.
- The agents list starts each of its commands (switch, restart, sleep, wake, start an agent, place a pane, reopen, forget, save) in a call of its own, so a closing popup never takes one with it.
- After cswap chooses "Copy to … and continue", Claude asks to confirm the copy ("Copy this session to …?") with Go Back as its default. cswap now chooses Continue when the confirmation names the same account as the copy, and presses Enter only once the cursor is on Continue.
- A copy counts only once Claude waits at its prompt on the new account and herdr no longer shows the terminal as blocked. Before, the question going away was enough, so cswap reported a copy while Claude still waited on the confirmation.
- If anything else follows the copy, cswap presses nothing more, and the switch reports `started: false` with a note to answer it in the terminal.
- cswap counts Claude as past its start only from its live prompt: the input box at the bottom with only Claude's own indented lines below it, no dialog on screen, and herdr not showing the terminal as blocked or in error, all steady for a second after cswap's last key. Before, an old prompt box higher on the screen could pass for Claude at its prompt, so cswap reported a resume or a copy while Claude still asked.
- Enter on the confirmation goes only while it still names the account the copy named.
- Names given in the rename dialog reach the terminal's label. The dialog closes first and the agents list writes the label, as it does every label it writes, in a call of its own.
- The sidebar footer (save, auto-sleep, restore asleep, the PATH check, opening the dashboard) runs its cswap commands in their own calls. Each frees its busy state at a deadline, so a lost answer can't block it for the rest of the session.

Released in [#34](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/34).

## [1.12.3] - 2026-12-10

### Added
- Claude Code 2.1.341 asks before resuming a conversation another account started ("This session belongs to another account"), with Exit as its default. A switch, restart or wake now answers "Copy to … and continue": Claude copies the conversation to the account it runs on, and the original stays with the account that started it.
- cswap presses keys on that question only when it is sure: the dialog matches exactly (the title as a whole line, the three options in order with one cursor, nothing below the hint), it appeared after the launch, Claude on the new account is in front right before each key, and Enter goes only once the cursor is on the copy.
- A copy counts only if Claude still runs after it. Anything else is left alone, and the command reports `started: false` with "Claude asks which account keeps the conversation; answer it in t7", which the list shows.
- The watch ends as soon as Claude's prompt shows, so a resume Claude doesn't question waits no longer than before.
- `cswap herdr switch`, `restart` and `wake` add `copied` and `note` to their `--json` output.

### Fixed
- A switch, restart or falling asleep in the agents list always ends: with its result, its error, or at its deadline (the command's timeout plus 15 s) if cswap's answer never comes. The row then clears, and the toast says where cswap sees the agent running now. Before, a lost answer left the row on "switching…" for good.
- Every window shows the busy row. If the window running the switch closes, another one clears the row at its deadline.
- An agent that is switching, restarting or falling asleep isn't switched again until that is done, and a switch request is run by only one copy of the agents list.
- The list runs each cswap command once. It finds cswap by asking for its version and keeps the path it found. Before, a switch that failed or timed out was run again from the next place cswap might be installed, which could stop and start the agent twice.
- A request the list picks up more than 10 s late is dropped with a toast, not silently.

Released in [#33](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/33).

## [1.12.2] - 2026-12-09

### Added
- Settings › Updates installs an update, not just checks for one. "Install update" shows each step (downloading, checking, installing, refreshing), then offers to restart the dashboard on the new version. Quitting always works during an update, and a half-done swap is finished or undone first.
- `cswap extensions` lists each extension as installed and current, installed and changed, or not installed, and changes nothing. `cswap extensions refresh` updates the installed ones that changed. Both work offline and take `--json`.
- `cswap extensions refresh` never installs an extension you don't have, keeps edited herdr files as `.mine`, and keeps what setup chose: the cswap binary, PATH and cswap folder that the service and the shims use, and whether the service is on.
- Settings has a "Refresh extensions" button with a report of each one.

### Changed
- `cswap update` also brings cswap's extensions up to date: the herdr layout, the cswap skill, the usage service and the PATH shims. The new binary does this, since it carries the new files. The installer does the same when it upgrades an existing install. `cswap refresh [account]` still fetches usage.

Released in [#32](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/32).

## [1.12.1] - 2026-12-09

### Added
- The herdr footer's Add machine is now Machines, a panel that lists every machine with its state (connected, connecting, needs login, unreachable, off), with Add machine at its foot.
- Each machine has an on/off switch. herdr can't pause a machine, so off is cswap's: `cswap herdr machine off` records what brings the machine back (name, target or `--via` command, session, temporary) in `~/.cswap/herdr-machines-off.json`, then has herdr forget it, while its terminals keep running there.
- On adds the machine again under the same name and drops the record once herdr lists it. A failed add keeps the record and shows the error.
- A machine whose entry holds something cswap can't give back keeps its switch on and disabled, with the reason. When an off machine and another machine share a name, both rows show and neither switch moves until one is renamed or deleted, and a rename never takes an off machine's name.
- The eye hides a machine from this window: it stays connected, but leaves the agents list, its machine sections and the Spaces popup. herdr's own "needs you" note, its sound and the status bar's agent count still include it, since only herdr can change those.
- Rename (`hc machine rename`) carries this window's pins, folds and hidden state to the new name. Delete asks first and says what is forgotten, and on an off machine it drops cswap's record. Log in shows when a machine needs one and runs `hc machine login` in a tab here.
- Each machine section folds: click its heading's name or its chevron. A folded machine shows only its heading, its agent count and the most urgent state, and the + still starts a new space. With one machine, nothing changes.
- Folds and hidden state are kept on this computer by machine name.
- Each machine section has its own "No space" group.

### Changed
- Pins belong to the computer you look from. The agents list keeps them in this window's own store, so a pin made on one computer no longer shows on another. On first start it takes over its own terminals' `herdr.pinned` labels and the older list, and it never writes or clears `herdr.pinned`, which herdr's window, its phone app and other mods read.
- Names travel. The computer that runs a terminal puts the name its list gives or keeps on the terminal as `cswap.name`, and other computers' lists, pane headers and tab bars show it. Only the owner writes a terminal's labels, so a name given on another computer stays that computer's. A sleeper in a tab named "cswap" shows that name, not its address.
- An agent waiting for you is yellow again: a soft yellow halo with a dot in the list's status cell, and yellow "Needs you" in the section header, pane header, side bar, Spaces popup and tab dot. herdr colours "blocked" red in every theme, so the colour comes from the theme's warning, else its yellow (ansi3).
- An error is no longer folded into "needs you". It keeps a red "!" (or "Error") in the list, pane header, side bar, tab dot and Spaces popup, and sorts with the agents that need you.
- Every machine heading after other content, Pinned included, has the same gap and line above it, and the same small gap under it as a space heading.
- Folded space headings stack as a compact list, one row's height each. An open space has a small gap under its heading and a section gap after its last row.

### Fixed
- A sleeping agent on another computer shows its agent's icon. The sleeper labels its terminal `cswap.agent=<agent>` beside `cswap.asleep`, and the computer running an older sleeper adds the label. With no label, the row shows a plain agent icon.
- A running agent on another computer no longer shows "Asleep for 13h". herdr's word that an agent is working, idle or done beats an old `cswap.asleep` label, and the computer running the terminal clears such a label.
- Wake works on a sleeping agent on another computer. It presses the sleeper's wake key only when herdr shows cswap's sleeper in front of that terminal, and otherwise presses nothing and says why.
- Close agent tree closes another computer's sub-agents too, and never mixes up their numbers with this computer's.
- A terminal counts only in a space on its own computer, never in a same-named space here.

Released in [#31](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/31).

## [1.12.0] - 2026-12-08

### Added
- Claude Code usage is matched to its account for the whole conversation whenever cswap's herdr saves saw it running on that account, and split between accounts when it was switched. Antigravity conversations are matched the same way. Conversations cswap never saw stay "account unknown", since they can't be matched afterwards.
- On Linux, every background usage sample also notes which account each running agent uses, so agents started outside herdr, or ending between herdr saves, are matched too. Only agents cswap launched count, and only when their account and conversation can be read.
- For Overview, % usage puts every account on one time axis: a sparkline of its percent, where it is now, a cycle's average at its end and its gain, and how many resets of each kind the range holds. A click on a row picks the account.
- Under the % usage chart, the account's cycles: a short bar of how full each got, its peak, what it gained, how it ended (↺ counts restores), this computer's tokens and value, the value per point gained, and the model that took most of its tokens. Gained adds up every rise, so restores can take a cycle past 100%, and with readings missing it is the least it was.
- An agent whose terminal ends (Ctrl+C, `/exit`, a tab closed by mistake) stays in the herdr sidebar as a closed row in its place, with its sub-agents. A click reopens it in its conversation, and ✕ forgets it. New commands: `cswap herdr closed` and `cswap herdr reopen`.

### Changed
- The Analytics page is two blocks. On top, one table of accounts with "Overview" first for every account together, as tall as the accounts need up to about 40% of the page (never fewer than four accounts), scrolling with ↑↓. Under it, the tabs show the picked row: Summary, % usage, Tokens, Spaces and Activity.
- The account table shows the agent as a dot and a column instead of per-agent groups, and drops the last-four-cycles column, the pace sentence and the footnote. It says "weekly cycle" only when every cycle is a week; otherwise each row names its own, such as month for a Codex Free account.
- The account table's cycle bar is the same short `⁝` bar as under the % usage chart. The share bars of Summary and Spaces, and the Limits card, keep their long `━` bars.
- Tokens, Spaces and Activity show only the picked account's use on this computer. Summary adds an account's limits, and a 30-day split by account or by model.
- The Resets tab is now % usage: a braille chart of an account's percent used over time, green under 50%, yellow to 80% and red from 80%, with a soft fill, the percent at the right and the dates under it. Each reset is a straight drop marked planned, early or restored (usage given back within the cycle).
- Where readings stop for long enough to see at the zoom, the % usage line stops too and faint grey dots bridge the gap. A shorter gap, such as a night on the 4-week view, is drawn through.
- A dotted line in the pace's colour runs from now to the reset toward where the pace lands, or says "used up" or "runs out". ←→ move a crosshair that reads the time, percent, cycle and its restores so far, Home and End jump to the ends, and `r` picks 1, 4 or 12 weeks or every reading.
- The projection at the reset is marked `~` and waits until enough of the cycle has passed. A stale or expired reading shows "stale" with no percentage or countdown. This computer's tokens and value count requests between the cycle's own boundaries, not whole days.
- Gemini Neon, Hydrogen, Flash 3.8 and Flash 3.6 use the base model price for documented thinking levels. Steps whose log names no model stay unpriced.
- Partly unpriced totals show the priced part as a floor, such as `$26,804+`, and name the unpriced models.
- The pane header's side peek, center peek and full page change that view only. Before, each click pinned the agent to that mode, so it ignored Settings › Look from then on. Pins are set only in an agent's Open as menu, which gains "Default" (follow the setting). Every earlier pin is cleared.

### Fixed
- A monthly limit's tokens no longer count requests from before its reset.
- Idle accounts no longer show resets that never happened.
- The 90-day range is 90 days, not 91.
- The Codex login in the home folder is no longer taken for a managed account.
- `cswap herdr install` reports the layout's real version. It said 1.10.0 in 1.11.0.

Released in [#30](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/30).

## [1.11.0] - 2026-12-08

### Added
- cswap keeps quota readings for every reported window and reads older usage history. Readings are kept for one year by default.
- `cswap usage sample` fetches the accounts that are due and imports the Codex quota readings it can attribute. `cswap usage service`, or Settings → General → Usage, runs it in the background.
- `cswap usage resets` shows when quota reset, the usage before each reset, and how complete each cycle's readings are.
- `cswap usage report` shows this computer's tokens and API list value for Claude Code, Codex, Antigravity and Grok Build, grouped by model, account, agent, project, herdr space or day. Its JSON includes daily usage, a year of activity and streaks.
- `cswap usage scan` rebuilds the local ledger, and `cswap usage prices update` updates list prices. `cswap herdr save` records where each conversation ran.

### Changed
- The dashboard's Analytics page is rebuilt with five tabs: Overview, Resets, Tokens, Spaces and Activity. It shows how much of each account's week went before the reset, and this computer's tokens and API list value by model, account, agent, herdr space and project folder, with a 12-month heatmap. It reads the logs in the background, and unpriced models show `?`.
- The herdr layout's settings "Agents open in" and "Sub-agents open in" have one-word choices that fit on one line.
- The badge on herdr space headers is gone, and pane gaps are back to 8 px.

### Fixed
- Side peek in the herdr layout opens the agent as a pane beside its parent, and the parent narrows to make room. Its header has center peek, full page and close, and close puts it away while the parent widens back.
- Dragging in the agents list reorders agents in a space and moves them to another space, and Escape cancels. A drag starts only after a real move, so a click never drops an agent somewhere by accident.
- Agent names stay when a tab closes or an agent moves.
- ✕ puts an agent away without greying or renaming its row.
- A woken agent keeps its place in the list. Sleeping agents and agents put away have their own fold arrow, which folds without waking them, and folds are remembered.
- Pinned and priority rows lead with the agent's name, then its space.
- Tree lines start under the parent's icon and run unbroken. Rows, groups and spaces follow one spacing grid, and sub-agents use the same text size as agents.
- The sidebar keeps its width across restarts.

Released in [#29](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/29).

## [1.10.0] - 2026-12-08

### Added
- `cswap herdr sleep <terminal>` stops an idle agent the way a restart does and leaves a small sleeper in its terminal, which keeps its tab, place and sub-agents. An idle Claude Code holds about 300 MB, plus about 200 MB for its MCP servers; the sleeper holds about 6 MB.
- The sleeper shows "💤 <name> is asleep · press Enter to wake". Enter wakes the agent in the same terminal, on the same account, in the same conversation, and the sleeper's process becomes the agent, so nothing of it stays behind.
- Text typed or pasted into a sleeper, which is how `hc send` delivers a message, wakes it and goes to the agent as its first prompt, so a message sent to a sleeping agent is not lost.
- `cswap herdr wake <terminal>` wakes an agent from outside. Ctrl+C in the sleeper leaves it stopped and prints the line that starts it by hand.
- Sleep refuses an agent in a turn, one waiting for your answer, one with sub-agents or helpers at work, and one whose conversation cswap can't tell, and says why. A sleeping terminal carries the herdr label `cswap.asleep`, set to the time it fell asleep.
- `cswap herdr ls` lists sleeping agents, with `"asleep": true` in its JSON. `info`, `switch` and `restart` on a sleeping agent say to wake it first.
- In the herdr layout a sleeping agent keeps its row, dimmed, with 💤 and how long it has slept, and a click wakes and shows it. The agent menu has Sleep or Wake after Restart agent; Sleep is off, with the reason, while the agent is in a turn, needs you, or has sub-agents at work.
- The layout puts idle agents to sleep after the timer in Settings, one at a time, never the focused agent, one shown on screen, or a sub-agent.
- After herdr was stopped, the saved agents come back asleep when the setting says so, and the restore dialog has a "Back asleep" switch.
- A save writes sleeping agents down as asleep and a restore brings them back asleep. `cswap herdr restore --asleep` brings every saved agent back asleep, so nothing loads until it is woken. An automatic save counts a sleeping agent as back, so saving goes on after such a restore.
- New settings under Shell: "herdr sleep after" (Off, 15 or 30 minutes, 1 or 2 hours; 30 minutes by default) and "herdr restores asleep" (on by default). `cswap herdr sleep-policy --json` prints them, and `cswap herdr save --json` carries them as `sleep`.
- A Spaces row in the herdr footer opens every space, grouped by machine, with its agent count and status. A click jumps the list to that space, and drag reorders.
- With more than one machine, the agents list is grouped by machine, with a divider between them. A machine that can't be reached stays, greyed and marked offline.
- Settings › Look › Space marks: letters or colours.
- Drag an agent from the list onto the panes. A preview shows where it lands: the edge of a pane splits it, and the middle replaces the agent there, which keeps running.
- Settings › Look sets how agents open from the list: "Agents open as" (full page) and "Sub-agents open as" (center peek). The agent menu has Open as for one agent: side peek, center peek or full page.
- `cswap setup` does the guided part of an install, and `install.sh` and `install.ps1` run it once the binary is in place. It finds bash, zsh and fish, says which rc file it would change, and asks once whether to wire them. On Windows it writes your PowerShell profile, which the installer now passes along.
- `cswap setup` lists the agents that aren't installed with each vendor's install command and installs the ones you name. It offers PATH shims, recommended when herdr is on the machine since herdr starts agents by bare name, and offers to link the cswap skill.
- `cswap setup` ends with what changed and the one command that undoes it, `cswap uninstall`. Run it again at any time; what is done already is left alone. Without a terminal and without `--yes`, it changes nothing and says how to run it.
- `cswap setup --yes` takes every recommended answer, `--server` does the same for a machine with no screen and leaves out the dashboard hints, and `--agents claude,codex` installs those agents too, asking before each unless `--yes` or `--server` is given. So one line installs everything: `curl … | bash -s -- --server --agents claude,codex`.
- `cswap install-agent` lists each agent, whether it is installed, its version and the command cswap would run. `cswap install-agent <agent>` shows the vendor's official install command, asks, runs it in your terminal and then checks `<agent> --version`. An agent that is already installed gets its own update command instead, such as `claude update`.
- The install commands come from each vendor's docs: Claude Code, Codex, Antigravity and Grok Build all have a native installer for Linux, macOS and Windows. The README lists them with their sources.
- Settings › Harness has an "Installed" row for each agent, with its version. Enter shows the exact command and asks, and the dashboard steps aside while it runs, as it does for a sign-in.
- `cswap instructions section on` adds a short block at the end of `~/.cswap/instructions.md`: what cswap is, `cswap agent-info`, how to start an agent on an account, and what to leave to you. It sits between `<!-- cswap:begin … -->` and `<!-- cswap:end -->` markers, and nothing outside them changes.
- `cswap instructions section update` brings the block up to date, and `section off` takes it out. It is off until you turn it on, and the Instructions page has a "cswap section" row that switches it.
- A cswap skill, `integrations/skills/cswap/SKILL.md`, tells an agent when to use cswap, how to check that it is installed, how to install it, and the daily commands.
- `cswap skill install` links the skill for each installed agent, after asking: `~/.claude/skills/cswap` for Claude Code, `~/.agents/skills/cswap` for Codex and Grok Build, and `~/.gemini/config/skills/cswap` for Antigravity, the folders each vendor's docs name. Each link points at cswap's own copy in `~/.cswap/skills/cswap`, so a newer cswap brings the newer text to every agent.
- Anything else already called `cswap` in a skills folder is left alone. `cswap skill remove` and `cswap uninstall` remove only the links cswap made.

### Changed
- The herdr Spaces block is gone. Every space is a header in the agents list, empty ones too, with "empty · + new tab", and right-clicking a header opens herdr's space menu.
- The accounts view keeps each agent's status. Rows end in fixed columns, so nothing shifts when a status changes, and the time moves to the tooltip.
- The pane header's buttons are side peek, center peek, full page and close, and the choice sticks to the agent. An agent in a split opens in that split, whichever of its rows you click.
- A quieter frame: the focused pane has a soft border instead of the accent colour, and the gaps are narrower.
- The agents list reads herdr's lists once per draw instead of dozens of times, and keeps its rows until something changes. Its timers stop while herdr's window is off screen, and the save check slows to every 10 minutes then instead of stopping, so a restore after a crash stays recent.
- cswap now edits its own marked block in the instructions file, and only when you turn it on, where 1.8 said cswap never edits the text. Before each change the main file is parked in `~/.cswap/parked/instructions/`. When the markers are broken, cswap can't tell which text is its own, so it changes nothing and says so.
- `install.ps1`'s `-Profile` switch no longer hides PowerShell's own `$PROFILE`. It is now an alias of `-AddProfile` and means the same as `-Yes`.
- `cswap agent-info` lists the new commands among those to leave to the user.
- ✕ on a sleeping or waking agent hides it, as it does for an awake one. ✕ on a shell with sub-agents running closes nothing and says why.
- Nothing moves the last pane of a space, or an agent to another machine.
- Sleep works on Linux only for now. On other systems `sleep` and `restore --asleep` say so.

### Fixed
- A sub-agent you opened directly is listed once, under its parent. It was also listed on its own.
- An install or update that fails says so, instead of showing the old version as a success.

Released in [#28](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/28).

## [1.9.0] - 2026-12-07

### Added
- `cswap instructions sync` brings everything in step at once. It makes the main file if there is none, from an agent's file or from the backup copy, makes the folder of an installed agent that has none, links every agent that doesn't read the main file, and syncs their accounts. Files in the way move to `~/.cswap/parked/instructions/` as before, and nothing is deleted.
- `s` on the dashboard's Instructions page does the same. It shows what it will do, line by line, and asks first.
- An agent that is installed but has never run has no `~/.codex` or `~/.gemini`, so it would start without your instructions. The Instructions page shows it as "no folder yet", and Enter makes the folder and links the file. `cswap instructions share <agent> --create` does the same for one agent.
- When more than one agent doesn't read the main file, Health offers on one line to link them all, and Enter does it.
- An agent that keeps a file of its own, has no instruction file, or has no folder gets a Health note of its own, and Enter links it after you confirm. Before anything is set up, a note offers to share one file across the agents. These are notes, not warnings; Health still warns when a sharing agent's link was saved over or the main file is gone.

### Changed
- An agent whose own copy is newer than the main file is left alone by sync, because which text to keep is your choice. Choose on its row, or with `take` or `repair`.
- cswap makes no folder for an agent that isn't installed, since an empty folder would list a root login that can't start. Those show as "not installed".

Released in [#27](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/27).

## [1.8.0] - 2026-12-06

### Added
- `cswap instructions setup` makes `~/.cswap/instructions.md` from your `~/.claude/CLAUDE.md` (or `--from <file>`), then makes `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and `~/.gemini/AGENTS.md` links to it. Grok Build reads Claude Code's file, so it follows, and accounts follow their agent's file through sync.
- Nothing is deleted: each file in the way moves to `~/.cswap/parked/instructions/` first.
- A backup copy, `~/.cswap/instructions.backup.md`, follows the main file. If the main file is lost, `cswap instructions restore` brings it back.
- Sharing is set per agent. `cswap instructions unshare codex` gives Codex a plain copy, and `share codex` links it again.
- When an editor saves over a link with a plain file, `cswap instructions repair` puts the link back and parks the copy. `cswap instructions take <agent>` makes that copy the main file instead, and parks the old one.
- An Instructions page in the dashboard, after Sync on the `I` key, shows the main file in colour (headings, lists, code and tables), with its size, when it changed, and how much of Codex's 32 KiB budget is left. Enter opens the whole file in a reader that scrolls. The page is view only; edit the file in your own editor.
- Below the file come each agent and its accounts, and whether each one reads the main file. Enter on an agent lists what you can do (share, stop sharing, put the link back, or use its copy as the main file), each confirmed first, and `R` puts a link back.
- Health warns when a sharing agent reads a copy instead of the link, when the main file is gone, and when the file nears Codex's budget. Enter on the warning fixes it.

### Changed
- The instruction file of an agent you share it with is the one place cswap writes into an agent's own folder.

Released in [#26](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/26).

## [1.7.1] - 2026-12-01

### Added
- Codex has its own permission presets in the list: Read Only, Ask for approval and Full Access, next to Approve for me. Each sets Codex's approval rule and its sandbox together, as Codex's `/permissions` menu does.
- Claude Code has "Manual, bypass on Shift+Tab" (`--allow-dangerously-skip-permissions`). It starts asking as usual, and lets you switch to bypass permissions during the session.
- An account that keeps its own copy of a shared file shows a warning on the Health page. Enter repairs the account, as `cswap sync --repair` does: after you confirm, its own copies move to `~/.cswap/parked/` and are replaced by links. The Sync page's `R` key does the same.

### Changed
- Each permission option shows the agent's own name for it beside cswap's, as the agent's status line or permission menu shows it, such as Claude Code's `⏵⏵ bypass permissions on` and Codex's `Full Access`.
- The details under the list explain each option in plain words and show the exact flags cswap adds, such as `--dangerously-bypass-approvals-and-sandbox`.
- Five colours instead of three: green can only read, blue asks you, purple writes on its own within limits, marigold has a model review its requests, and red runs unchecked.
- "Needs sandbox" is now a short SB tag, explained in the legend.
- Settings saved by 1.7.0 keep their meaning, and their launches pass the same flags.

Released in [#25](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/25).

## [1.7.0] - 2026-12-01

### Added
- Pressing Enter on, or clicking, Start in or Sandbox opens a picker that lists every option the agent has, one per line.
- A coloured dot shows how much each option lets the agent do without asking. Green asks first or can only read, yellow acts on its own within limits (editing files, working inside a sandbox, or having a model review each request), and red runs with no checks at all.
- An AI tag marks the modes where a model reviews requests: Claude Code's Auto, Codex's automatic approval review and Grok's Auto.
- A box under the list explains the highlighted option. Arrow keys, `j`/`k` or the mouse move the highlight without saving, Enter or a click on the highlighted option saves it, and Esc closes the picker unchanged.
- "Agent default" names the value the agent will use, such as "Agent default · Manual", read from the agent's own config files for each cswap account and for your own login, never from login files. It says "differs by account" when your accounts disagree, and "unknown" when a config file can't be read, rather than guessing.

### Changed
- Folder trust, start mode and sandbox for each agent moved from the Harness tab to their own tab, Settings → Permissions, grouped by agent.
- "Agent default" finds config files the way the launcher does, including `CODEX_HOME`, `CLAUDE_CONFIG_DIR` and `GROK_HOME`. It respects Claude Code's `disableAutoMode`, and shows a `GROK_SANDBOX` set in your shell apart from your saved choice. A project's own settings can still change the mode an agent starts in.
- Antigravity's Auto is marked "Needs sandbox". Choosing it turns Antigravity's sandbox on, and the Sandbox picker won't offer Off while Auto is chosen.
- Codex's Bypass and automatic approval review each set their own sandbox. The Sandbox row shows the sandbox Codex will really use, and your saved sandbox choice comes back when you pick another mode.
- Antigravity's sandbox shows as "On (if supported)". On Ubuntu, AppArmor blocks the user namespaces it needs by default, so Antigravity quietly runs Auto as manual mode. Its log names the fix: an AppArmor profile that lets `agy` create user namespaces.
- Launches are unchanged. Saved settings pass the same flags as in 1.6.0, and 1.6.0 can read settings saved by 1.7.0.

### Fixed
- A click made just as a picker opens or closes no longer lands on the page behind it. Before, such a click could turn on folder trust.
- Long Codex permission profile names keep their start and end visible, including names with emoji or tabs.

Released in [#24](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/24).

## [1.6.0] - 2026-12-01

### Added
- New rows for each agent under Settings → Harness, all off unless you turn them on, so a launch is unchanged until you do: "Start in", "Sandbox" and "Trust the folder it starts in".
- "Start in" is the permission mode a session starts in, such as accept edits, auto, plan, or skip all checks. The modes that turn checks off say so.
- "Sandbox" is the sandbox a session runs in, where the agent has one. For Codex that is read-only, workspace-write or full access. Antigravity and Grok have their own sandboxes, and Claude Code gets one through its session settings.
- "Trust the folder it starts in" stops the agent asking whether it may trust a new folder, such as a fresh worktree, which held up agents that herdr starts with a task. Turn it on only if you trust what is in any folder you start that agent in.
- Claude Code saves folder trust in the cswap account it starts on, and leaves Claude's root login alone. Codex, Antigravity and Grok get it for that session only, so cswap writes nothing into `~/.codex`, `~/.gemini` or `~/.grok`.
- Every Antigravity model group shows its own limits. Gemini and the Claude & GPT group (Claude Opus, Claude Sonnet) each show a weekly and a five-hour limit, on the Usage page, on each account's card and in `cswap usage`.
- Each Antigravity account lists which models are in each group. `m` on the Accounts or Usage page shows the lists in full.
- herdr switch, restart, save and restore resume an Antigravity conversation by its ID.

### Changed
- Antigravity is no longer marked experimental.
- A flag you type yourself always wins over a default. Agent subcommands such as `codex login` or `agy models` get no defaults, and herdr keeps a session's mode and sandbox when it switches, restarts or restores it.
- A limit that hasn't started yet shows as unused, with no reset time.
- Auto-pick and the "use next" suggestion go by Gemini's limits, so a full Claude & GPT group no longer stops cswap from picking that account for Gemini work.
- Antigravity has no spare resets and doesn't report its plan to command-line tools, so cswap shows neither.
- Settings files that cswap merges for a session are written privately (mode 0600) and passed by path, so their contents never show in a process list or in herdr's save. Files older than 30 days are cleaned up.

### Fixed
- One account file that cswap can't read no longer stops every agent from starting. cswap skips that account with a warning, and every other account and agent still starts.
- A limit type cswap doesn't know yet, such as one written by a newer cswap, is read as a plain limit instead of failing. 1.6.0 also saves its new limits in a form 1.5 can read.

Released in [#23](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/23).

## [1.5.1] - 2026-11-20

### Added
- New setting "herdr keeps to cswap", on by default. Turn it off and the layout only tells you about a PATH problem instead of fixing it.

### Changed
- The herdr layout fixes herdr's PATH by itself. When it starts, and every ten minutes, it runs `cswap herdr path --auto`, which restarts herdr's core with the cswap shims first when they are missing. Running programs keep running.
- A restart that leaves herdr as it was is noted and not tried again unless you ask, so the fix can't restart herdr in a loop. Two layout windows never both restart the core.

### Fixed
- After a reboot, an agent that herdr starts by a bare name, such as `hc run claude …`, runs through cswap again. Before, if herdr was started without the shims on its PATH, it ran on the root login.

Released in [#22](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/22).

## [1.5.0] - 2026-11-16

### Added
- Right-click an agent in the herdr layout and choose Rename…. A top-level agent is renamed through its tab, and a sub-agent gets a small dialog with its name shown on its row.
- A + on each space header in the agents list opens cswap's start menu for that space.
- Right-click an agent for Show on the right, Show below, and Hide or Unhide. A pane's ✕ hides an agent and leaves it running.
- An eye icon in the Agents header shows hidden agents or leaves them out.

### Changed
- The herdr top bar no longer shows tabs, because the agents list is enough. It shows the current space and tab.
- Hidden agents stay greyed under their last space, and tabs with no agent show in the agents list.
- Countdowns of a day or more show hours too, such as `2d 14h` instead of `3d`. Within a day they stay `14h 05m`, and within an hour `47m`.

Released in [#19](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/19), [#20](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/20) and [#21](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/21).

## [1.4.0] - 2026-11-15

### Added
- `cswap herdr path` says whether herdr starts agents through cswap. herdr's core keeps the PATH it started with, so when something started it without the cswap shims, an agent started by a bare name ran on the root login.
- `cswap herdr path --fix` restarts herdr's core with its own environment and the shims first on its PATH. Running programs keep running.
- The dashboard offers that fix under Integrations when there is something to fix.
- The herdr layout shows a notice when herdr started with a PATH that skips cswap.

Released in [#18](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/18).

## [1.3.2] - 2026-11-14

### Fixed
- The automatic herdr save no longer stops for good. One save written without herdr's holder id made every later save take the file for a list from before a stop and leave it alone, so agents started after that were missing from a restore.
- A saved list now counts as from before a stop only when herdr's core started after it was written and one of its agents no longer runs where it did.

Released in [#17](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/17).

## [1.3.1] - 2026-11-12

### Changed
- Commands about the installed program itself, such as `codex update` and `claude update`, run on the agent's own home, whatever account is the default or named with `--cswap=`.

### Fixed
- `codex update` works when it runs through cswap. Before, it ended with "Could not detect the Codex installation method", because cswap moves Codex's home to the account's folder.

Released in [#16](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/16).

## [1.3.0] - 2026-11-12

### Added
- `cswap herdr save` and `cswap herdr restore`. cswap writes down which agent, account and conversation runs in which herdr terminal, and brings them back after herdr was stopped or the machine restarted.
- A terminal that is back at a shell gets the launch typed into it. One that is gone is started again under the parent it had.
- Automatic saving: the layout asks every minute and cswap saves when one is due, every 10 minutes unless you change it, or never. A list from before a stop is never overwritten by an automatic save.
- A row above the herdr footer shows the time of the last save, with Save and Restore. The restore dialog lists every saved agent, restores one or all, and copies the line that starts an agent by hand.

Released in [#15](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/15).

## [1.2.0] - 2026-11-12

### Added
- Optional PATH shims, so a bare `claude`, `codex`, `agy` or `grok` reaches cswap from every program, not only from a shell. `cswap shims on|off|status` turns them on or off, and `cswap uninstall` removes them. Health warns when herdr is installed and the shims are off.
- `cswap herdr restart <t>`, and "Restart agent" in the herdr layout's menu, restart an agent on the same account and conversation.
- `cswap dashboard <page>` opens the dashboard on a page, and the herdr button opens Usage.
- On Resets, Enter or a second click fades the other accounts.

### Changed
- Switch and restart clear the prompt before typing the launch, type it again when the shell swallowed it, and refuse while sub-agents are working. `--force` goes ahead anyway, and the herdr layout asks first.
- Sub-agents start on their own agent's default, not on the parent's account.
- Health and Accounts are grouped by agent.

Released in [#14](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/14).

## [1.1.0] - 2026-11-12

### Added
- A herdr layout in `integrations/herdr/`: accounts in the + menu, a right-click that moves an agent to another account or starts a sub-agent under it, Ctrl+click to move or close several agents at once, each agent's account in the list, and the dashboard in a popup from the sidebar.
- `cswap herdr install` and `cswap herdr status`, and an Integrations page (key `i`). The layout is fetched from this repository, not built into the binary. An install writes only `layouts/cswap.*` and `mods/cswap-*`, and keeps any file of yours in the way as `<file>.mine`.
- `cswap herdr ls` shows which account each terminal's agent runs on.
- Overview has a DEFAULT column with a star.

### Changed
- Usage is fetched in rounds: one request per login per interval, shared between open dashboards. The header's "updated" and "next in" times now agree.
- The dot in front of an account name stays a dot on every page but Accounts.

### Fixed
- Switching an agent that is its terminal's own program no longer ends the terminal.

Released in [#13](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/13).

## [1.0.0] - 2026-11-12

cswap is now an account manager for four coding agents, with a terminal dashboard. Before, it switched Claude Code profiles.

### Added
- Four agents: Claude Code, Codex, Antigravity (`agy`) and Grok. Each keeps its own login, the root login, and any number of accounts beside it. Accounts share everything but the login.
- A dashboard. A bare `cswap` opens it, with pages for an overview, usage, resets, accounts, root logins, sync, running sessions, analytics, health, settings and help.
- `cswap <agent>` starts an agent on its default account. `--cswap` opens a picker, `--cswap=<account>` names one, and `--cswap=a,b,c` takes the first that is free.
- Settings → Shell chooses which agents each shell wraps.
- `cswap herdr switch <terminal> <account>` moves a running agent to another account on the same conversation. `cswap herdr info` and `cswap herdr menu` report accounts for herdr menus.

### Changed
- Usage is fetched in rounds: one round per interval, each login asked once, and two open dashboards share the rounds.
- Coming from 0.6, run `cswap migrate` to move the old profiles. Nothing is migrated unless you ask.

Released in [#12](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/12).

## [0.6.3] - 2026-08-18

### Added
- `cswap usage` shows the default Codex login from `~/.codex/auth.json` after the Claude accounts, with the same bars, percentages and reset times: account-wide limits first, then any per-model limit.
- cswap only reads `~/.codex` and never refreshes its token. An expired token says to run `codex` once.
- With no Codex install, no login, an unusable `auth.json`, an expired token or no network, the Codex block doesn't show at all, and a user without Codex never pays for a request.

### Changed
- cswap now reaches a third endpoint, `chatgpt.com/backend-api/codex/usage`, besides Anthropic's two. The README says so.

Released in [#11](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/11).

## [0.6.2] - 2026-08-18

### Added
- `cswap doctor` lists shadowed names with file counts, dangling links, missing folders, missing logins and attached processes. `cswap doctor --repair` moves a shadowing entry to `~/.local/share/cswap/shadowed/` and puts the link back. It never merges into `~/.claude` and never deletes.
- Usage and refresh failures show their HTTP status, so a 401 reads differently from a 429. `invalid_grant` is reported as final.

### Changed
- Migration runs only with `cswap migrate`, and other commands print a one-line reminder. Before, any command, even `cswap --version`, rewrote `config.toml` and renamed profile folders, including under running sessions.
- `cswap migrate`, `cswap remove` and `cswap doctor --repair` refuse to touch a profile with a running claude (Linux).
- A profile with no credentials shows "not logged in", with no error number and no usage request spent on it.

### Fixed
- A real file or folder where a profile's link belongs is now reported. Before, cswap left it alone without a word, so claude could spend hours writing transcripts into it that `~/.claude` and every other profile couldn't see.
- Links are replaced in one step, so the path is never missing. Before, a running claude could find nothing there and create a real folder in the link's place.

Released in [#10](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/10).

## [0.6.1] - 2026-08-18

### Changed
- `default` is the live `~/.claude` login, and cswap only reads it. It has no profile folder, aliases or config entry.
- A profile is an account: one per account, keyed by email, with aliases as labels and its own folder, login and tokens.
- `cswap login <email>` takes an account email and sets up its folder before claude runs, so the folder never moves. It no longer adopts the current login.
- Old configs move from `[[account]]` to `[[profile]]` without moving any folder, so `CSWAP_ACTIVE` keeps working in open terminals. The old credential store is set aside, never merged into a profile.
- Login files are made private (0600) again after every login and before every launch.

### Removed
- `cswap default <account>` no longer swaps the live login. Use `cswap activate`, `cswap run`, or claude's own `/login`.
- The `accounts/` credential store. No code path copies credentials between logins any more, and cswap never writes to `~/.claude`.

### Fixed
- A profile whose email matches the live login runs on its own folder and tokens, shows its own usage and refreshes its own token. Before, it ran on `~/.claude` and showed the default's usage.
- A profile made with `cswap login --new` no longer ends up with real `plugins/`, `projects/` and `sessions/` folders that hide the shared links.
- Profiles no longer share `backups` or `.git` with `~/.claude`, and older profiles drop those links by themselves. A shared `.git` made git treat the profile as part of `~/.claude`.

Released in [#9](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/9).

## [0.5.1] - 2026-07-22

### Fixed
- `cswap activate` with no account opens the picker again. Before, it failed with "no account ''". Upgrading the binary fixes it even in shells still running the old shell integration.

Released in [#8](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/8).

## [0.5.0] - 2026-07-22

### Changed
- When the shell integration isn't loaded in a terminal, `cswap activate` checks `~/.zshrc` and `~/.bashrc`. If the line is already there, it says to open a new terminal or run `source ~/.zshrc`, instead of asking you to add it.
- The README and `cswap --help` describe the default from 0.4.0, including that `cswap default <account>` writes to `~/.claude`.

### Removed
- Per-account history isolation (`isolated = true`). History is always shared. Old configs still load, stale `isolated =` lines are removed with a one-time notice, and profiles that were isolated keep their own `projects/`.

Released in [#6](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/6) and [#7](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/7).

## [0.4.0] - 2026-07-21

### Changed
- There is no stored default any more. The default is whoever is logged into the live `~/.claude`, and a bare `claude` uses it with no setup.
- `cswap default` shows the live login and whether it is registered. `cswap default <account>` swaps the live login to that account.
- Swapping away from a registered account saves its current tokens first, so they stay usable. Swapping away from an unregistered login asks you to type `yes`, or pass `--yes`, because its credentials exist nowhere else.
- `cswap list` and `cswap usage` start with a Default section, and "active" means only `CSWAP_ACTIVE`.
- Old `default = "…"` lines are removed from the config on first run, with a one-time notice. `cswap remove` warns when the account is still the live login.

Released in [#5](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/5).

## [0.3.2] - 2026-07-21

### Added
- `cswap usage` shows a card per account with a bar, percentage and reset countdown for every limit, including per-model ones.
- `cswap watch` shows the same view on a timer. `r` refreshes now, and `q`, `Esc` or `Ctrl+C` quits.

### Changed
- `cswap -h` is grouped into Setup, Accounts, Session and Limits.
- `cswap list` is a table with one row per account: status, account, alias and usage.

### Fixed
- Network requests time out after 5 seconds to connect and 20 in total, so one unreachable endpoint can't hang `cswap list`.

Released in [#4](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/4).

## [0.3.1] - 2026-07-21

### Added
- Every command run without its arguments opens a picker or prompt.
- `cswap alias list`, `cswap alias create` and `cswap alias remove`.
- Removing an account asks you to confirm.

### Changed
- An account is its email. Names are gone, and aliases are the only labels, usable everywhere.
- Usage shows one line per limit window.
- Older configs, stores and profiles keyed by name move to emails by themselves on first run.

Released in [#3](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/3).

## [0.3.0] - 2026-07-21

### Added
- `cswap login --new` logs into a fresh account inside cswap, without touching the live `~/.claude` login.
- Aliases. The email is an account's identity, and its name and aliases are labels.
- `cswap list` shows Default and Active lines above a table of profiles.
- Usage is coloured like the status line: green below 70%, yellow below 90%, red above.

### Changed
- `cswap login --name <name>` on a login that is already registered stops with an error and points to `cswap login --new`.

Released in [#2](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/2).

## [0.2.0] - 2026-07-21

### Added
- `install.sh`, runnable with `curl`, detects the platform, checks the download's checksum, installs to `~/.local/bin` and asks before adding the shell integration to `~/.zshrc` or `~/.bashrc`. `--yes` and `--no-modify-rc` skip the questions.
- `cswap upgrade` updates cswap from GitHub Releases, checks the SHA-256 and replaces the binary in one step.
- `cswap list` mentions a newer version, checked at most once a day and only in a terminal. `CSWAP_NO_UPDATE_CHECK=1` turns this off.
- A bare `cswap` shows the full help, and `cswap help <command>` explains each command with examples.

Released in [#1](https://github.com/sidhanthapoddar99/claude-swap-rs/pull/1).

## [0.1.0] - 2026-07-21

The first release of cswap: a fast multi-account switcher for Claude Code, in one Rust binary.

### Added
- Named Claude Code accounts. `cswap login` captures the current login under a name, and `cswap remove` forgets one without touching `~/.claude`.
- Each account is a profile that shares `~/.claude` through links, so settings, plugins, MCP servers, skills, agents and conversation history are set up once and seen by every account. `claude -r` lists the same conversations on every account.
- An account can keep its own history with `isolated = true`.
- `cswap default <account>` sets the account a bare `claude` uses everywhere, `cswap activate <account>` sets it for one terminal, and `cswap run <account>` runs once on an account.
- `cswap list` shows each account's 5-hour and 7-day usage, and `--quick` skips the usage requests. `cswap watch` is a live usage view that refreshes every 300 seconds, or every `-i <seconds>`.
- Shell integration with `eval "$(cswap shell-init zsh)"`, or `bash`, wraps `claude` so the active or default account applies. `command claude` skips cswap.
- cswap only reads `~/.claude` and `~/.claude.json`, talks only to Anthropic's token refresh and usage endpoints, and sends no telemetry.
- Builds for Linux, WSL and macOS.

[Unreleased]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.24.0...HEAD
[1.24.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.23.1...v1.24.0
[1.23.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.23.0...v1.23.1
[1.23.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.22.0...v1.23.0
[1.22.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.21.1...v1.22.0
[1.21.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.21.0...v1.21.1
[1.21.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.20.1...v1.21.0
[1.20.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.20.0...v1.20.1
[1.20.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.19.0...v1.20.0
[1.19.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.18.4...v1.19.0
[1.18.4]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.18.3...v1.18.4
[1.18.3]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.18.2...v1.18.3
[1.18.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.18.1...v1.18.2
[1.18.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.18.0...v1.18.1
[1.18.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.17.0...v1.18.0
[1.17.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.16.2...v1.17.0
[1.16.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.16.1...v1.16.2
[1.16.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.16.0...v1.16.1
[1.16.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.15.0...v1.16.0
[1.15.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.14.0...v1.15.0
[1.14.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.5...v1.14.0
[1.13.5]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.4...v1.13.5
[1.13.4]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.3...v1.13.4
[1.13.3]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.2...v1.13.3
[1.13.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.1...v1.13.2
[1.13.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.13.0...v1.13.1
[1.13.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.8...v1.13.0
[1.12.8]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.7...v1.12.8
[1.12.7]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.6...v1.12.7
[1.12.6]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.5...v1.12.6
[1.12.5]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.4...v1.12.5
[1.12.4]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.3...v1.12.4
[1.12.3]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.2...v1.12.3
[1.12.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.1...v1.12.2
[1.12.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.12.0...v1.12.1
[1.12.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.11.0...v1.12.0
[1.11.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.10.0...v1.11.0
[1.10.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.7.1...v1.8.0
[1.7.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.7.0...v1.7.1
[1.7.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.6.0...v1.7.0
[1.6.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.5.1...v1.6.0
[1.5.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.5.0...v1.5.1
[1.5.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.3.2...v1.4.0
[1.3.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.3.1...v1.3.2
[1.3.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.3.0...v1.3.1
[1.3.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.6.3...v1.0.0
[0.6.3]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.6.2...v0.6.3
[0.6.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.5.1...v0.6.1
[0.5.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/sidhanthapoddar99/claude-swap-rs/releases/tag/v0.1.0
