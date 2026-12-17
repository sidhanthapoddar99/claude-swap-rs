# Changelog

What changed in each cswap release. Releases before 1.6.0 are listed on the
[GitHub releases page](https://github.com/sidhanthapoddar99/claude-swap-rs/releases).

## 1.13.4

- herdr's automatic save goes on after herdr was stopped. It used to leave the
  whole list alone for as long as one agent was not back, so new work was not
  saved. Now each agent from before the stop waits in the list, beside what
  runs, until its conversation is back in any terminal or you dismiss it: the
  ✕ in the Restore dialog, or `cswap herdr restore <terminal> --dismiss`. A
  save by hand keeps them too. The footer counts only the agents still to
  restore.
- The automatic restore after a stop tries an agent that did not come back
  again, after 2 and after 10 more minutes, and then leaves it to the Restore
  dialog, which says why. One failed try used to end it for the whole list. It
  starts only the agents that ended with the stop, not one you closed since.
- The footer of herdr's sidebar has a **fastgate** row under cswap, where
  fastgate is installed. It opens `fastgate tui` over the window: the tests
  and checks that run on this machine. **Show fastgate in the sidebar**, in
  Settings under Integrations, turns the row off.
- Herdr restore keeps failed and skipped conversations with their reasons,
  recognises conversations that moved, and checks that a sleeper stays up.
  Startup waits for the PATH check and retries failed launches up to twice.
- Opening the dashboard no longer opens the Antigravity sign-in page in the
  browser. When an Antigravity login was missing or dead (agy installed but
  never signed in, signed out, or a token Google no longer accepts), the
  usage check ran `agy`, which signed in by itself through the browser
  because it could still reach your terminal, and did it again at every
  refresh. cswap now runs every agent it starts by itself (usage, model
  lists, version checks) with no terminal and no browser, so the account
  shows "sign in needed" instead. Only signing in yourself opens the browser.

- A sleeping agent in the herdr agents list keeps the conversation title it
  showed awake, such as "Internet lagging and slow", instead of the plain
  "Claude Code". The sleeper reads the title from the conversation (Claude's
  own or the one you gave it with `/rename`, or a Codex thread's name) and
  puts it on its terminal, as the awake agent did, so the list on another
  computer sees it too. A Claude conversation with no title shows its first
  prompt, cut short. `cswap herdr ls --json` lists a sleeper's `title`, which
  fixes agents already asleep without waking them.
- herdr's Restore agents dialog groups its rows, like the agents list: **By
  date** (Today, Yesterday, This week, Older) or **By space**, and it remembers
  which. Each row leads with its chat title and has one short state, such as
  "to restore" or "asleep". Agents to restore come first in their group, and
  agents already running are folded away at the end. `cswap herdr restore
  --json` lists each agent's `title`, `active_at`, `space`, `place`,
  `there` ("running" or "asleep" when it needs no restore) and `can_wake`
  (false for a sleeper whose folder is gone). A restore goes on when you close
  the dialog.
- A very long conversation with no title no longer slows `cswap herdr ls` and
  the restore list: only the last 16 MB are searched for one.
- Settings has an **Integrations** tab with a herdr section. The four herdr
  settings moved there from the Shell tab, and "herdr sleep after" is now
  **Auto sleep after**: off, 5, 10 or 30 minutes, or 1, 2, 6 or 24 hours. Off
  now means that cswap puts no agent to sleep by itself: a restore or a reopen
  also brings agents back awake. Agents already asleep stay so.
- New setting **Keep pinned agents awake**, on by default: an agent pinned in
  the agents list is never put to sleep by the timer, and comes back awake
  after a stop of herdr, still pinned if its terminal is a new one. Sleep in
  its menu and `cswap herdr sleep` still work on it. With auto-sleep off the
  setting does nothing, so `cswap herdr restore --asleep` then brings pinned
  agents back asleep too.

- A program an agent leaves running can no longer hang cswap's usage or
  model checks, and a timed-out check on Windows now ends the whole process
  tree.

## 1.13.3

### Disable an account, and choose the pages that show it

- `v` on an account, or **Enable and show in tabs…** in its menu, opens a
  dialog with two kinds of box: **Enable account**, and **Show in tabs** with
  Overview, Analytics, Usage and Resets under it. Space or Enter toggles one,
  and it is saved at once. Everything is on by default, so no account changes.
- The Accounts page shows the same table for the picked account in an
  **Enable and show** card above Details, when there is room for all of it.
- A disabled account is never picked by itself: not as the default, not by
  `--cswap=auto`, not from a list such as `--cswap=a,b,c`, not by a herdr
  switch or a resumed conversation's owner. A launch that names it is refused
  and says how to enable it. Disabling the default moves the default to the
  next enabled account, or to the root login when none is left.
- A disabled account's usage is not fetched in the background or sampled. Its
  history stays. The dashboard lists it on the Accounts page only, dimmed and
  tagged `disabled`; its page choices are greyed and kept. Agents already
  running on it go on, but nothing starts on it again: a herdr switch or
  restart to it is refused before the agent is stopped, a sleeper on it does
  not wake (and a running agent on it is not put to sleep), and
  `cswap herdr restore` and `reopen` skip it with a one-line note and keep it
  saved, so enabling the account brings it back.
- Health, its badge, Overview's Attention tile, `cswap doctor`, the
  Instructions page and `cswap instructions` leave disabled accounts out.
- A default found on a disabled account (an older cswap, a copied file or an
  edit by hand) is moved to the next enabled account, or to root, the first
  time cswap reads it, with one line saying so. Disable, enable, hide, show
  and the default's moves take the same locks, so two at once cannot leave
  the default on a disabled account.
- Account settings keep fields a newer cswap wrote, and page names it knows,
  when this one saves them. An older cswap that saves this account's settings
  turns the account back on.
- An account hidden from a page is left out of that page's list and its
  totals, and the page says how many it left out beside its title, such as
  `Usage · 2 hidden`. Its usage is still fetched. "Show in tabs" turns every
  page on or off, and shows `[-]` when only some are on.
- New commands: `cswap disable <account>`, `cswap enable <account>`,
  `cswap hide <account> <pages…|all>` and `cswap show <account> <pages…|all>`.
  `cswap list` says which accounts are disabled and which pages leave one
  out; `cswap list --json` and `cswap root --json` have `enabled` and
  `hidden_in`. `cswap usage`, `cswap resets`, `cswap usage resets`,
  `cswap sync`, `cswap suggest`, the launch pickers, `cswap herdr menu` and a
  conversation's owner in `cswap herdr info` leave disabled accounts out
  unless one is named. `cswap usage report` leaves out a disabled account's
  tokens, as the dashboard's Analytics does.
- Use next on Overview offers only accounts Overview shows. Overview and
  Resets say so when they leave every account out.

### A new Claude start mode

- Claude Code has a new start mode, "Auto, bypass on Shift+Tab": it starts in Auto, where a model reviews each tool call, and adds bypass permissions to the Shift+Tab cycle (`--permission-mode auto --allow-dangerously-skip-permissions`), like "Manual, bypass on Shift+Tab" does for Manual.

### Fixed

- cswap runs its work on a thread with a 16 MB stack. An unoptimised Windows
  build overflowed the 1 MB main-thread stack, even on `cswap --version`.

## 1.13.2

### Where the tokens go: the split by kind, and the cache share

- The Tokens tab has a card that splits the tokens of the filter by kind: cache
  read, cache write, new input and output. Each has its tokens, its value at its
  own price and its share of all the tokens, with the reasoning in the output
  under it. A screen with no room for the card keeps the line of counts, or has
  neither.
- `g` on the Tokens tab has a new grouping, `kind`: the bars split by kind of
  token, in the colours the card then has.
- The cycle table has a new column, CACHE: how much of what this computer sent
  in the cycle came from the cache. On a narrow screen it stays longer than
  PEAK, $ PER 1%, TOP MODEL and the bar. The Summary tab has the same share of
  the filter's tokens.
- `cswap usage report` shows the split. In the JSON it is `by_kind` in each
  total, and the kinds add up to the total.
- `cswap usage resets --json --cache-pct` adds the same share to each cycle, as
  `cache_pct`. Only with that flag does the command read the agents' logs, so
  without it it is as quick as before.
- A cell of a bar now has the colour of the part that fills most of it, so a
  thin part no longer hides a thicker one beside it.

### Prices for new models, from models.dev

- A model that neither the prices in cswap nor LiteLLM's list has is now looked
  up on [models.dev](https://models.dev), among the models of Anthropic, OpenAI,
  Google and xAI. Before, its usage had no value until one of the two lists got
  it.
- The search starts in the background as soon as the report or the dashboard
  meets such a model. While models.dev does not have it, the next searches wait
  3, 6, 12 and then 24 hours. Seven days after the first one they stop, and the
  download made every 7 days can still find it.
- `cswap usage prices` is new. It shows the price of each model used on this
  computer, where the price is from and how old it is, and for a model with no
  price when the next search is. `--refresh` downloads both lists now, `--all`
  shows every model with a price, `--json` is for programs.
- `cswap usage report` and the Analytics tabs name the models that have
  models.dev's price. In the JSON they are in `models_dev_models`, in each total.
- Every price change that a download brings is a line in
  `~/.cswap/usage/prices-log.jsonl`, with the old and the new price. As before,
  all usage is valued at the current price, also the usage from before a change.
- When models.dev cannot be read, the known prices stay. The report says so,
  and when it is tried again: after 10 minutes, 30 minutes,
  1 hour, then every 3 hours.

### Fixed

- The Claude models in Antigravity, such as `claude-opus-5-5-high`, now get the
  price of the model without the effort in the name. They had none.

## 1.13.1

### Analytics: a cycle runs from one reset to the next, of any kind

- A cycle now begins and ends at any reset: a planned one, an early one, or
  one that gives usage back within the week. When a week that resets on
  Friday is given back on Monday, Friday to Monday is one cycle and Monday to
  Friday the next. Before, the table folded a restore into its week as a
  count (`planned ↺5`), and GAINED could pass 100%.
- ENDED says which reset ended the cycle: `planned`, `early`, `restored`, or
  `partial` for one that gave back only a part, such as 80% to 40%. A fall of
  less than five points is taken as noise in the reading.
- It says `reset` when more than 30 minutes passed between the readings around
  it and the first one after is over 10%: all of it may have been given back
  and some used again. On the chart the crosshair says why: `kind not known · no
  reading for 4.8h`.
- `% usage` of Overview counts those three together under MID-WEEK, and the
  chart's legend names them all. The column was RESTORED.
- The `cycle` filter is the time since the latest reset of any kind. So are
  the tokens and the value beside each account, whose percent column is now
  headed WEEKLY LIMIT. ←→ step over every reset.
- AT RESET, the pace on the % chart and the mark on each account's bar count
  from the start of the cycle, and after a partial reset from what it left.
  Before, they counted from the start of the week and read too low once usage
  had been given back.
- After a planned reset, the cycle begins at the reset also when the account
  stood idle first. Before, it began at the first use.
- The % chart still shows the weekly limit, with its resets marked as before.

### The pace counts from the latest reset on every page

- The pace mark on the bars of Overview, Usage, Accounts, Root and Resets, the
  limits on the Summary tab, and the `runs out … early` warning, also in `cswap
  usage`, count from the latest reset of any kind, as AT RESET does. Before,
  they counted from the start of the week, so after usage had been given back
  the mark stood too far along and the warning could stay away.
- An account that stood idle after a reset counts its pace from the start of
  the vendor's new week, which begins at the first use. The idle time is in its
  cycle, but no part of the pace.
- A limit that would reach 100% within a minute of its reset lasts to it, and
  is not said to run out.
- The warning now waits as long as AT RESET does: for a day, or a quarter of
  the time to the reset when that is under four days, and never under 15
  minutes. Before, it waited for a
  twentieth of the limit's whole period.

### `cswap usage resets` has the same cycles

- Its cycles are cut at every kind of reset too, for every limit. In the JSON
  each cycle has a new field, `ended`: the `kind` of the reset that ended it,
  in the same words.
- The JSON has a new list, `open_cycles`: the cycle going on now of each limit,
  with no `end` and no `ended`. `cycles` still has closed ones only, each with
  its `end`. The text lists the open ones last.
- Its resets list the ones within a week too, with the `kind` `restored`,
  `partial` or `reset` (it is not known how much was given back). A planned one
  is still `scheduled`, and every other field is as it was. `used_before` and
  `peak_used` are of the cycle the reset ended.

## 1.13.0

### Analytics: one time filter, and back through time

- One filter holds for every Analytics tab: `24hr`, `7d`, `30d`, `3mo`,
  `all` or `cycle`. `24hr` is one day, midnight to midnight, and `←` goes to
  yesterday. `cycle` is the cycle of plan usage going on now. `r` goes
  through them, and a click picks one. Before, the % chart had its own range,
  and Summary and Activity had none.
- The cycle table stands under the filter on every tab: the cycles of plan
  usage, newest first, with when each began and ended, how full it got and
  what this computer used in it. It shows five at a time, and the wheel
  scrolls it. With Overview picked it has every account's cycles.
- A double click on a cycle, or `c` and Enter, filters every tab to it, and
  the `cycle` filter says which one, such as `cycle · 3–10 Dec`. `←` and `→`
  go to the cycle before or after. Another filter, or Esc, leaves it. An
  account with no cycles on record says so and keeps the dates chosen before.
- The window moves back through time on every tab: ←→, the mouse wheel over a
  chart, or a drag. It stops at the oldest data, the bar says when you are
  not at now, and `End` comes back. The crosshair and the picked bar moved to
  `,` and `.`, or Shift with ←→.
- The % chart has a one-day view with the hours under it.
- The % chart tells what was read from what was not, without colour too: a
  filled area for readings, a bright dash with nothing under it across a
  stretch without any, and dots to a `◇` for the pace to the reset. Each
  reset is an upright under `P` planned, `E` early or `↺` restored, or a
  number where several fall together. Lines mark 50% and 80%, where the
  colour turns.
- Pointing at the % chart, clicking it or moving the crosshair shows the
  date, the time and the percent there, and says whether it was measured, is
  an estimate, or is the projected pace.
- `w` counts by the day or by the week: the averages on Summary, Tokens,
  Spaces and Activity, and the bars on Tokens. The oldest bar says when it
  holds less than a week.
- Two keys changed: `←` no longer goes to the menu on this page, and `Home`
  and `End` no longer jump to the first and last account. Use `h` or `Esc`
  for the menu, and `g` and `G` for the accounts (on Tokens, `g` is the
  grouping).
- Models have short names, such as `Opus 4.5` and `GPT-5.1 Codex`. Two that
  would read alike keep their full ones.
- On a small terminal (84×22) the accounts fold into one line and the cycle
  table into another, so the tab keeps the room. Amounts are no longer cut at
  the edge, and the Tokens legend names every model.
- Activity brackets the weeks it counts and puts their dates over the
  numbers. Names in the tables stay beside their numbers on a wide screen.
### Conversations come back on the model they last used

- A conversation that cswap resumes (wake, restore, reopen, account switch)
  comes back on the model it last used, not the one it was started with. A
  `/model` switch inside the conversation no longer gets undone when the
  terminal sleeps and wakes. Only a launch that named a model changes: its
  `--model` (or Codex's `-c model=`) takes the model from the agent's own
  files, which are Claude's transcript, Codex's rollout and Grok's session
  summary. A launch without one already follows the agent's settings. A
  Claude alias such as `opus[1m]` stays as written while the model is still
  an Opus, and a `/model` to "Default" drops the recorded `--model`. When
  the files name no model, the recorded options stay as they were.
  Antigravity keeps its options as recorded. Saves keep the launch options.
  `CSWAP_DEBUG=1` says when no model was found.
### `cswap models`: the newest model of each agent, read live

- New `cswap models [agent]`: the models each agent can run, read live from the agent itself on the account `cswap <agent>` would start on. `--latest` gives the newest model of each family (astra, sol, neon, hydrogen, …) with the exact start command, such as `codex --no-daemon -m gpt-6.3-astra` or `agy --model gemini-4-neon-high`. `--json` gives documented fields for agents, and `--refresh` skips the ten-minute cache. A list that cannot be read is reported as an error for that agent, never replaced by an old one. This replaces reading `~/.codex/models_cache.json`, which can lag behind the live catalog.
- `cswap models` answers at once from lists kept up to 12 hours. A list older than 10 minutes starts one silent background refresh for the next call. It prints JSON for a program or an agent and text for a person; `--json` and `--text` decide instead. The cswap skill and `cswap agent-info` now tell agents to take model names from `cswap models --latest --json`.

### Start a signed-out account, and `--native`

- An account that is not signed in now starts when a person runs it from a
  terminal: cswap prints one line, and the agent's own sign-in runs on that
  account and saves the login there, as `cswap login` does. Run by a program,
  a script or a herdr wake, the launch still stops, and now also names the
  agent's own login: `cswap --native <agent>`.
- `cswap --native <agent> [args…]` runs an agent on its own login, the same as
  `cswap <agent> --cswap=root [args…]`. `--cswap=native` is a plain word for
  `--cswap=root`.
- `cswap list`, the dashboard and the launch read sign-in through one shared
  check, `Account::signed_in`.

## 1.12.8

### One account per login: person plus workspace or organization

- Two people in one ChatGPT Business workspace could not both be added: cswap
  took the shared workspace ID for the login.
- A Codex login is identified by its person and workspace. A Claude login is
  identified by its person and organization. Different logins can now be added
  even when they share a workspace or Claude user. Duplicate checks and shared
  usage require both IDs to match. Older accounts pick up the new IDs when
  cswap refreshes their local login.
- The token ledger reads each Codex login as it is signed in now, so a
  coworker's account in the same workspace no longer takes your rollouts.
  While any account that sees a rollout has no known workspace, the
  workspace alone no longer decides who made it, so a shared `sessions`
  folder cannot credit your rollouts to a coworker.
- A missing or unreadable login file no longer wipes the IDs cswap saved for
  an account. A root login that is signed out, or signed in with an API key,
  no longer takes another account's usage or pairs with it in the list.
- Resuming a Claude conversation picks the account in the conversation's
  organization when one person has accounts in two organizations, ahead of
  an account whose organization cswap has not read yet.

## 1.12.7

### Claude Code's folder trust, by repository

- With Claude folder trust on, cswap trusts the Git repository root when you
  start in a checkout. A linked worktree uses the main checkout when Git's
  metadata identifies it. Added folders and folders outside Git can inherit
  trust from their parent folders.
- The same setting reuses explicit external `CLAUDE.md` import approvals for
  that repository from your other Claude accounts, including the root login.
  Each account keeps its own explicit refusals. cswap leaves the root login's
  settings untouched.

### herdr: pinned agents stay pinned while asleep

- Pinned agents stay in herdr's Pinned section while asleep and after waking.
  You can unpin an agent while it sleeps.

## 1.12.6

### herdr: a switch or a restart takes 2–3 s, not 8

Measured on one terminal, with Claude Code 2.1.345: a switch where Claude
copies the conversation took 8.4–8.7 s and now takes 2.0–3.1 s; a restart
with no question took 7.8 s and now takes 2.3–2.9 s.

- The launch line no longer waits on `hc send`. herdr types the line at
  once, then waits 5 s for an agent turn, which a shell never starts.
  cswap watches the launch while the send runs. It stops the send only
  once the screen showed the line (once more than before the send) and
  the agent runs. A send whose line was not seen is waited for, so a line
  herdr still holds back is never left to be typed later. When the screen
  could not be read before the send, the screen proves nothing and the
  send is waited for. The line is typed again, or given up on, only after
  the send has ended, as before. A send that has not typed its line after
  90 s ends the launch with an error.
- A launch is seen running as soon as the kernel or herdr has the agent in
  front. The kernel's program in front is the leader of the terminal's
  foreground process group, and only one that runs, leads that group, and
  shares the terminal's session and tty counts. herdr sees a new program
  150–450 ms later. An agent that a wrapper starts as its child is seen
  running through herdr's view, so a switch, restart or wake of Codex,
  Antigravity or Grok reports it started.
- Keys are as strict as before, and stricter. A key goes in only while
  herdr has Claude in front, not a shell, and the kernel has the same
  program in front wherever it can be read. The watch for Claude's
  question starts once both agree. A Claude under a wrapper never gets a
  key: its question is left to a person, and the launch says the agent is
  not seen running.
- Every watch reads the screen and herdr's status every 100 ms, counted
  from the start of one read to the next. The check before each key reads
  only the program in front, not every process.
- Claude counts as at its prompt after 0.3 s when the screen shows the
  live prompt and herdr says idle the whole time, but only once herdr's
  status changed since the watch began. Otherwise it is still 1 s.
- The second Ctrl+C that stops an idle Claude comes after 150 ms. Other
  agents still get 350 ms.
- `cswap herdr switch --json` and `restart --json` give `timings`: each
  step and when it ended. `CSWAP_TIMINGS=1` prints them to stderr as they
  happen.

## 1.12.5

### herdr: a switch from the sidebar runs

- A switch or a restart chosen in the agents list never started. The
  list takes the request while it draws itself, and herdr runs that work
  at once, inside the drawing. Its first redraw there threw ("cx.notify()
  is not allowed during the render phase"), so the row sat on
  "switching…" until its deadline and cswap was never run. The same held
  for every request the list takes (sleep, new sub-agent, place, rename,
  scroll to a space). Each now starts only once the drawing is done.
- If a switch fails after its row shows "switching…", the row is freed at
  once, not at its deadline.
- The trace gives an error's message, and where it was thrown on its own.

### Claude Code's copies: resumed on their account, and saved by their new ID

- After a switch, restart, wake, reopen or restore that resumes a Claude
  conversation, cswap reads the conversation ID Claude runs from its
  session file. After a copy that is the copy's new ID. cswap saves it
  where the save had the old one, at once, without changing when the save
  was made. Before, the save kept the old ID, so the next restore resumed
  the original on the new account and Claude asked again and made another
  copy.
- A restore, a wake or a reopen resumes a conversation on the account that
  Claude binds it to, when the save names another account. So does a bare
  `claude --resume <id>` through cswap's shim, unless `--cswap=` names the
  account. A script that types `claude --resume <id>` after a reboot no
  longer makes copies.
- cswap reads the owner from the `session-owner` records in the
  conversation's transcript, and matches it to the Claude account ID it
  keeps in each account's settings. It never opens a login file. Claude
  binds only records with `via`, so a conversation without one stays on
  the account the save names. Claude goes on there without asking.
- A restore watches for Claude's account question and answers it, as a
  switch does, unless Claude binds the conversation to the account it
  starts on.
- Claude Code 2.1.345 writes the conversation's title into the rule above
  its prompt (`──── Fix the deploy (Branch) ─`). cswap took that for
  something other than Claude's prompt. After every copy it waited 8 s,
  then said Claude still waited for an answer, and the switch reported no
  copy and saved nothing. A rule with a title now counts, so a switch with
  a copy takes about 8 s, not 14.
- Claude's session file has the last word: when Claude runs another
  conversation than the one it resumed, cswap reports the copy and saves
  the new ID, whatever it read on the screen. A restore of named terminals
  saves it too. A restore or reopen that watched for the question no longer
  waits on its own lock.
- What cswap writes down is only a conversation the agent's own files
  named. A launch whose files name none yet (Grok and Antigravity at start,
  or Claude a moment after a copy) leaves the save as it was, never with an
  empty conversation. After Claude asked, its files are read again while
  they name nothing yet, not only while they name the original.
- A restore no longer writes the save while it runs. A full restore's own
  save takes the conversation each agent runs now, and the save before is
  the list it restored from, as it was. A restore of named terminals, or
  from the save before, puts each agent that came back in place of its own
  entry only: the one with its terminal, agent and conversation. It changes
  no other entry, nor when the save was made. Before, it could leave a
  named agent on the account it no longer runs on, which kept automatic
  saves from writing.
- Only a launch that names no account gives way to the conversation's
  owner: the default, or an automatic start from the settings. `--cswap=`
  (`auto` too), the picker and a `CSWAP_CLAUDE` pin are kept.
- The owner check reads who the agent's own Claude login is signed in as
  now, as every cswap command does, in the PATH shim and in a waking
  sleeper too. Before, those two used what cswap stored at its last
  refresh. That holds for the account a launch would use as well, such as
  the default root login.
- A closed Claude agent reopened as Claude's copy leaves the closed list.
  `cswap herdr reopen --json` reports it by the key the list knows (the
  original conversation), and the original is not offered again.
- `cswap herdr info --json` gives the conversation's `owner`: cswap's
  accounts for it, and whether Claude binds it. Switch and wake JSON give
  `copied_from`, and their text names the copy's ID.

### herdr: a trace of the agents list's work

- The agents list keeps a trace in `~/.cswap/logs/herdr-list.log`, the
  last 500 lines. It holds each switch request on its way from the menu
  or the dialog to the list, the busy row and its run ID, and each cswap
  command: its start, when its program really started, its exit code and
  the first line of its stderr, or its timeout. `cswap herdr trace`
  prints it.
- The list's cswap commands name the list as the owner of the call they
  start in. Before, the call went to whichever view was running at that
  moment, which could be a popup that was closing.
- A switch that fails inside the list with an error says so in a toast.
  Before, it ended without a word.
- A click on an account the menu greys out goes in the trace, with the
  reason. A selection that has nothing to move traces `switch.none` and why,
  not a switch request.
- The trace makes its folder again when it is missing, at most every 30 s.
  Before, one failed attempt stopped the trace for the rest of the session.
- Every call the list, the footer and the new-agent flow start names the
  view that owns it, so a closing popup cannot drop it.
- Rows in a narrow sidebar: the account and time columns give way before
  the name, which keeps a few letters; the "Needs you" pill never shrinks.
  Sub-agent rows truncate their name too, and the fold arrow keeps its
  size.

### herdr: "Needs you" pill in the agents list

- An agent that needs input shows a yellow "Needs you" pill where its
  status mark sits, in place of the yellow halo with a dot. This covers
  top-level and pinned rows, agents closed from view, and sub-agent rows,
  including those under a sleeping parent.
- The pill's row grows to the left, so the time on that row sits just
  before the pill. Every other row keeps its mark and time where they were.
- In a narrow sidebar the name gives way first, then the time or the
  account. The pill is never cut.
- Errors keep the red "!". The rail and folded headings have room only for
  a 14px mark, so they keep the halo.

## 1.12.4

### herdr: a switch confirmed in its dialog runs

- A switch or a restart confirmed in the "Switch anyway" dialog (sub-agents
  at work, or a new conversation) now runs. Before, the switch could start
  as part of the closing dialog, so herdr dropped its answer and the row
  sat on "switching…" until its deadline.
- The agents list starts each of its commands (switch, restart, sleep,
  wake, start an agent, place a pane, reopen, forget, save) in a call of
  its own, so a popup that closes never takes one with it.

### Claude Code's confirmation of the copy

- After cswap chooses "Copy to … and continue", Claude asks to confirm
  the copy ("Copy this session to …?"). Its default is Go Back. cswap now
  chooses Continue when the confirmation names the same account as the
  copy, and presses Enter only once the cursor is on Continue.
- A copy counts only once Claude waits at its prompt, still on the new
  account, and herdr no longer shows the terminal as blocked. Before, the
  question going away was enough, so cswap reported a copy while Claude
  still waited on the confirmation.
- If anything else follows the copy, cswap presses nothing more. The
  switch reports `started: false` with a note to answer it in the
  terminal.

### Claude Code's account question: no early "done"

- cswap counts Claude as past its start (not asked, or the copy done) only
  from its live prompt:
  - the input box at the bottom of the screen, with only Claude's own
    indented lines below it;
  - no dialog anywhere on the screen;
  - herdr not showing the terminal as blocked or in error;
  - all of that for a steady second, read after cswap's last key.
- Before, an old prompt box left higher on the screen (by the Claude that
  was stopped, or above the question) could pass for Claude at its prompt.
  cswap then reported a resume or a copy while Claude still asked.
- Enter on the confirmation goes only while it still names the account the
  copy named.

### herdr: label writes and footer work run in their own calls

- Names given in the rename dialog reach the terminal's label. The dialog
  closes first, and the agents list writes the label. Before, the write
  started in the dialog and was dropped when it closed.
- The agents list writes every label (names it keeps, sleepers' labels)
  in a call of its own.
- The sidebar footer (save, auto-sleep, restore asleep, the PATH check,
  opening the dashboard) runs its cswap commands in its own calls. Each
  one frees its "busy" state at a deadline, so a lost answer can't block
  it for the rest of the session.

## 1.12.3

### herdr: switches always settle

- A switch, a restart or falling asleep in the agents list always ends:
  with how it went, with the error, or, if no answer comes back from cswap,
  at its deadline (the command's timeout plus 15 s). Then the row clears,
  and the toast says where cswap sees the agent running now. Before, a lost
  answer left the row on "switching…" for good.
- Every window shows the busy row. If the window that runs the switch
  closes, another one clears the row at its deadline.
- An agent that is switching, restarting or falling asleep is not switched
  again until that is done.
- The list runs each cswap command once. It finds the cswap program by
  asking for its version, and keeps only the path it found. Before, a
  switch that failed or timed out was run again from the next place cswap
  might be installed, which could stop and start the agent twice. A
  command runs a second time only when cswap has gone from where it was,
  so the command never ran.
- A switch request is run by only one copy of the agents list.
- A request the list picks up more than 10 s late is dropped with a toast,
  not silently.

### Claude Code's account question

- Claude Code 2.1.341 asks before it resumes a conversation another account
  started ("This session belongs to another account"), and its default is
  Exit. A switch, a restart or a wake now answers it with **Copy to … and
  continue**: Claude copies the conversation to the account it runs on, and
  the original stays with the account that started it.
- cswap presses keys only when it is sure:
  - The dialog matches exactly: the title as a whole line, the three
    options in order with one cursor, and nothing below the hint.
  - The dialog appeared after the launch.
  - Claude, on the new account, is in front right before each key.
  - Enter goes only once the screen shows the cursor on the copy.
- A copy counts only if Claude is still running after it. Anything else is
  left alone. The command then reports `started: false` with "Claude asks
  which account keeps the conversation; answer it in t7", and the list
  shows that line.
- The watch ends as soon as Claude's prompt shows, so a resume that Claude
  doesn't question waits no longer than before.
- `cswap herdr switch`, `restart` and `wake` add `copied` and `note` to
  their `--json` output.

## 1.12.2

### Updates and extensions

- Settings › Updates installs an update, not just checks for one. **Install
  update** shows each step (downloading, checking, installing, refreshing)
  and then offers to restart the dashboard on the new version. Quitting
  always works during an update; a half-done swap is finished or undone
  first.
- `cswap update` now brings cswap's extensions up to date too: the herdr
  layout, the cswap skill, the usage service and the PATH shims. The new
  binary does this, since it carries the new files. The installer does the
  same when it upgrades an existing install.
- `cswap extensions` lists each extension as installed and current,
  installed and changed, or not installed, and changes nothing.
  `cswap extensions refresh` updates the installed ones that changed. It
  never installs an extension you don't have, keeps edited herdr files as
  `.mine`, and keeps what setup chose: the cswap binary, PATH and cswap
  folder that the service and the shims use, and whether the service is
  on. Both work offline and take `--json`. Settings has a **Refresh
  extensions** button with a report of each one.
- `cswap refresh [account]` still fetches usage, as before.

## 1.12.1

### herdr: another computer's agents

- Pins belong to the computer you look from. The agents list keeps them in
  this window's own store, so a pin made on one computer no longer shows on another,
  and the other way round. On first start it takes over the pins it had:
  its own terminals' `herdr.pinned` labels and the older list. It never
  writes or clears `herdr.pinned`, because herdr's window, its phone app
  and other mods read that label.
- A sleeping agent on another computer shows its agent's icon. The sleeper
  now labels its terminal `cswap.agent=<agent>` beside `cswap.asleep`, and
  the computer that runs an older sleeper adds the label. With no label,
  the row shows a plain agent icon.
- Names travel. The computer that runs a terminal puts the name its list
  gives or keeps on the terminal as `cswap.name`, and the other computers'
  lists, pane headers and tab bars show it. A name given on another
  computer stays that computer's: only the owner writes a terminal's
  labels. A sleeper in a tab named "cswap" shows that name, not its
  address.
- A running agent on another computer no longer shows "Asleep for 13h".
  Herdr's word that an agent is working, idle or done beats an old
  `cswap.asleep` label, and the computer that runs the terminal clears a
  label like that.
- Wake works on a sleeping agent on another computer: it presses the
  sleeper's wake key there, but only when herdr shows cswap's sleeper in
  front of that terminal. Otherwise it presses nothing and says why.
- Close agent tree closes another computer's sub-agents too, and never
  mixes up their numbers with this computer's.
- A terminal counts only in a space on its own computer, never in a
  same-named space here.
- Each machine section folds. Click its heading's name or its chevron; a
  folded machine shows only its heading, the count of its agents and the
  most urgent state. The + still starts a new space. The fold is kept on
  this computer by machine name. With one machine, nothing changes.
- Each machine section has its own "No space" group.

### herdr: the Machines panel

- The footer's Add machine is now **Machines**, a panel that lists every
  machine with its state (connected, connecting, needs login,
  unreachable, off) and has Add machine at its foot.
- Each machine has an on/off switch. herdr can't pause a machine, so off
  is cswap's: `cswap herdr machine off` writes down what brings the
  machine back (name, target or `--via` command, session, temporary) in
  `~/.cswap/herdr-machines-off.json`, then has herdr forget it. Its
  terminals keep running there. On adds it again under the same name and
  drops the record once herdr lists it. A failed add keeps the record and
  shows the error. A machine whose entry holds something cswap can't give
  back keeps its switch on and disabled, with the reason. When an off
  machine and another machine share a name, both rows show and neither
  switch moves until one is renamed or deleted; a rename never takes an
  off machine's name.
- The eye hides a machine from this window: it stays connected, but leaves
  the agents list, its machine sections and the Spaces popup. The shown
  space stays until focus moves. herdr's own "needs you" note, its sound
  and the status bar's agent count still include it: only herdr can
  change those.
- Rename (`hc machine rename`) carries this window's pins, folds and
  hidden state to the new name. Delete asks first and says what is
  forgotten; on an off machine it drops cswap's record. Log in shows when
  a machine needs one and runs `hc machine login` in a tab here.
- Hidden state and folds are kept per viewing computer by machine name.

### herdr: needs input is yellow again

- An agent waiting for you shows a yellow mark again: a soft yellow halo
  with a dot in the list's status cell, and yellow "Needs you" in the
  section header, the pane header, the side bar, the Spaces popup and the
  tab dot. herdr colours its "blocked" state red in every theme, so the
  colour now comes from the theme's warning, else its yellow (ansi3).
- An error is no longer folded into "needs you": it keeps a red "!" (or
  "Error") in the list, the pane header, the side bar, the tab dot and the
  Spaces popup, and sorts with the agents that need you.

### herdr: spacing

- Every machine heading after other content, the Pinned group included,
  has the same gap and a line above it, and the same small gap under it
  as a space heading.
- Folded space headings stack as a compact list, one row's height each.
  An open space has a small gap under its heading and a section gap after
  its last row; the gap belongs to the open space, not to every heading.

## 1.12.0

### Analytics

- The Analytics page is two blocks. On top, one table of accounts, its
  first row "Overview" for every account together. It is as tall as the
  accounts need, up to about 40% of the page, never fewer than four
  accounts, and scrolls with ↑↓. Under it, the tabs show the row picked:
  Summary, % usage, Tokens, Spaces and Activity.
- The account table has no per-agent groups: the agent is a dot and a
  column. It drops the last-four-cycles column, the pace sentence and the
  footnote; the column groups say whose numbers are whose.
- The table says "weekly cycle" only when every cycle is a week. When they
  differ, each row names its own, such as month for a Codex Free account.
- Tokens, Spaces and Activity show only the picked account's use on this
  computer. Summary adds an account's limits, and a 30-day split by
  account or by model.
- The Resets tab is now **% usage**, a chart of an account's percent used
  over time. The line is drawn in braille, green under 50%, yellow to 80%
  and red from 80%, with a soft fill under it, the percent at the right
  and the dates under it. Each reset is a straight drop with a mark that
  says how it came: planned, early, or restored, when the vendor gave usage
  back within the cycle. Where readings stop for long enough to see at
  the zoom, the line stops too, and faint grey dots bridge the gap; a
  shorter gap, such as a night on the 4-week view, is drawn through. A
  dotted line in the pace's colour runs from now to the reset, toward
  where the pace lands, or says "used up" or "runs out". ←→ move a
  crosshair that reads the time, the percent, the cycle and its restores
  so far; Home and End jump to the ends. `r` picks 1, 4 or 12 weeks, or
  every reading.
- Under the chart, the account's cycles: a short bar of how full each got,
  its peak, what it gained, how it ended (↺ counts restores), this
  computer's tokens and value, the value per point gained, and the model
  that took most of its tokens. Gained adds up every rise, so restores can
  take a cycle past 100%; with readings missing it is the least it was.
- For Overview, % usage puts every account on one time axis: a sparkline
  of its percent, where it is now, a cycle's average at its end and its
  gain, and how many resets of each kind the range holds. A click on a row
  picks the account.
- The account table's cycle bar is now the same short bar of `⁝` as the
  cycles under the % usage chart. The share bars of Summary and Spaces,
  and the Limits card, keep their long `━` bars.
- The projection at the reset is marked `~` and waits until enough of the
  cycle has passed. A stale or expired reading shows "stale" with no
  percentage or countdown. This computer's tokens and value count requests
  between the cycle's own boundaries, not whole days.
- Claude Code usage is matched to its account for the whole conversation
  whenever cswap's herdr saves saw it running on that account, and split
  between accounts when it was switched. Conversations cswap never saw
  stay "account unknown"; they cannot be matched afterwards. Antigravity
  conversations are matched the same way.
- On Linux, every background usage sample also notes which account each
  running agent uses, so agents started outside herdr, or ones that end
  between herdr saves, are matched too. Only agents cswap launched are
  counted, and only when their account and conversation can be read.
- Gemini Neon, Hydrogen, Flash 3.8 and Flash 3.6 use the base model price
  for documented thinking levels. Steps whose log names no model stay unpriced.
- Partly unpriced totals show the priced part as a floor, such as
  `$26,804+`, and name the unpriced models.
- Fixes: a monthly limit's tokens counted requests from before its reset;
  idle accounts showed resets that never happened; the 90-day range was 91
  days; the Codex login in the home folder could be taken for a managed
  account.

### herdr

- An agent whose terminal ends (Ctrl+C, `/exit`, a tab closed by mistake) stays in the sidebar as a closed row in its place, with its sub-agents. A click reopens it in its conversation; ✕ forgets it. New commands: `cswap herdr closed` and `cswap herdr reopen`.
- The pane header's side peek, center peek and full page change that view only. Before, each click pinned the agent to that mode, so it ignored Settings › Look from then on. Pins are now set only in an agent's Open as menu, which gains **Default** (follow the setting). Every earlier pin is cleared.
- `cswap herdr install` reports the layout's real version. It said 1.10.0 in 1.11.0.

## 1.11.0

### Analytics

- Keep quota observations for every reported window and read older usage history. The default retention is one year.
- Use `cswap usage sample` to fetch due accounts and import attributable Codex quota observations. Use `cswap usage service` or Settings → General → Usage to run it in the background.
- Use `cswap usage resets` to see when quota reset, usage before the reset and how complete each cycle's measurements are.
- `cswap usage report` shows this computer's tokens and API list value for
  Claude Code, Codex, Antigravity and Grok Build. Group by model, account,
  agent, project, herdr space or day. JSON includes daily usage, a year of
  activity and streaks.
- `cswap usage scan` rebuilds the local ledger. `cswap usage prices update`
  updates list prices. `cswap herdr save` records where each conversation ran.
- The dashboard's Analytics page is rebuilt with five tabs: Overview,
  Resets, Tokens, Spaces and Activity. It shows how much of each account's
  week went before the reset, and this computer's tokens and API list value
  by model, account, agent, herdr space and project folder, with a 12-month
  heatmap. It reads the logs in the background. Unpriced models show `?`.


### The herdr layout: fixes after 1.10.0

- Side peek opens the agent as a pane beside its parent, and the parent
  narrows to make room. Its header has center peek, full page and close;
  close puts it away and the parent widens back.
- Dragging in the list reorders agents in a space and moves them to another
  space. Escape cancels. A drag only starts after a real move, so a click
  never drops an agent somewhere by accident.
- Agent names stay when a tab closes or an agent moves.
- ✕ puts an agent away without greying or renaming its row.
- A woken agent keeps its place in the list. Sleeping agents and agents put
  away have their own fold arrow, which folds without waking them. Folds
  are remembered.
- Pinned and priority rows lead with the agent's name, then its space.
- Tree lines start under the parent's icon and run unbroken. Rows, groups
  and spaces follow one spacing grid, and sub-agents use the same text size
  as agents.
- The badge on space headers is gone, and pane gaps are back to 8 px.
- Settings: "Agents open in" and "Sub-agents open in", with one-word
  choices that fit on one line.
- The sidebar keeps its width across restarts.

## 1.10.0

### The herdr layout: one sidebar list

- The Spaces block is gone. Every space is a header in the agents list, empty ones too, with "empty · + new tab". Right-click a header for herdr's space menu.
- A **Spaces** row in the footer opens every space, grouped by machine, with its agent count and status. A click jumps the list to that space. Drag to reorder.
- With more than one machine, the agents list is grouped by machine, with a divider between them. A machine that cannot be reached stays, greyed, marked offline.
- The accounts view keeps each agent's status. Rows end in fixed columns, so nothing shifts when a status changes, and the time moves to the tooltip.
- A sub-agent you opened directly is listed once, under its parent. It was also listed on its own.
- Settings › Look › Space marks: letters or colours.

### The herdr layout: drag, split and peek

- Drag an agent from the list onto the panes. A preview shows where it lands: the edge of a pane splits it, the middle replaces the agent there, which keeps running.
- An agent in a split opens in that split, whichever of its rows you click.
- The pane header's buttons are now side peek, center peek, full page and close. The choice sticks to the agent.
- Settings › Look sets how agents open from the list: **Agents open as** (full page) and **Sub-agents open as** (center peek).
- A quieter frame: the focused pane has a soft border instead of the accent colour, and the gaps are narrower.

### The herdr layout: faster

- The agents list reads herdr's lists once per draw instead of dozens of times, and keeps its rows until something changes.
- Its timers stop while herdr's window is off screen. The save check slows to every 10 minutes then, instead of stopping, so a restore after a crash stays recent.

### Guided setup

- A new command, `cswap setup`, does the guided part of an install. `install.sh` and `install.ps1` run it once the binary is in place, so both installers share one set of steps.
- It finds bash, zsh and fish, says which rc file it would change, and asks once whether to wire them. On Windows it writes your PowerShell profile, which the installer now passes along.
- It lists the agents that are not installed, with the vendor's own install command for each, and installs the ones you name.
- It offers PATH shims. They are recommended when herdr is on the machine, because herdr starts agents by their bare names.
- It offers to link the cswap skill for your agents (below).
- It ends with what changed, and the one command that undoes it: `cswap uninstall`.
- `--yes` takes every recommended answer. `--server` does the same for a machine with no screen and leaves out the dashboard hints. `--agents claude,codex` installs those agents too. So one line installs everything: `curl … | bash -s -- --server --agents claude,codex`.
- Without a terminal and without `--yes`, it changes nothing and says how to run it.
- Run it again at any time. What is done already is left alone.

### Install the agents from cswap

- `cswap install-agent` lists each agent, whether it is installed, its version and the command cswap would run.
- `cswap install-agent <agent>` shows the vendor's official install command, asks, runs it in your terminal, and then checks `<agent> --version`. An agent that is already installed gets its own update command instead, such as `claude update`.
- The commands come from each vendor's docs: Claude Code, Codex, Antigravity and Grok Build all have a native installer for Linux, macOS and Windows. The README lists them with their sources.
- In the dashboard, Settings › Harness has an **Installed** row for each agent, with its version. Enter shows the exact command and asks. The dashboard steps aside while it runs, the way it does for a sign-in.

### A cswap section in your instructions

- `cswap instructions section on` adds a short block at the end of `~/.cswap/instructions.md`: what cswap is, `cswap agent-info`, how to start an agent on an account, and what to leave to you.
- It sits between `<!-- cswap:begin … -->` and `<!-- cswap:end -->` markers. `section update` brings it up to date, and `section off` takes it out. Nothing outside the markers changes.
- It is off until you turn it on. It is the only text cswap writes into the main file. Before each change the main file is parked in `~/.cswap/parked/instructions/`, as for every other write.
- When the markers are broken, cswap cannot tell which text is its own, so it changes nothing and says so.
- The Instructions page has a **cswap section** row that switches it.
- This changes the 1.8 rule "cswap never edits the text" to "cswap edits only its own marked block, and only when you turn it on".

### A cswap skill for your agents

- The skill, `integrations/skills/cswap/SKILL.md`, tells an agent when to use cswap, how to check that it is installed, how to install it, and the daily commands.
- `cswap skill install` links it for each installed agent, after asking: `~/.claude/skills/cswap` for Claude Code, `~/.agents/skills/cswap` for Codex and Grok Build, and `~/.gemini/config/skills/cswap` for Antigravity. These are the folders each vendor's docs name.
- Each link points at cswap's own copy in `~/.cswap/skills/cswap`, so a newer cswap brings the newer text to every agent.
- Anything else already called `cswap` in a skills folder is left alone. `cswap skill remove` and `cswap uninstall` remove only the links cswap made.

### Smaller changes

- `install.ps1`'s `-Profile` switch no longer hides PowerShell's own `$PROFILE`. It is now an alias of `-AddProfile` and means the same as `-Yes`.
- `cswap agent-info` lists the new commands among those to leave to the user.

### Sleep: idle agents in herdr that use no memory

- `cswap herdr sleep <terminal>` stops an idle agent the way a restart does, and leaves a small sleeper in its terminal. The terminal keeps its tab, its place and its sub-agents. An idle Claude Code holds about 300 MB and its MCP servers about 200 MB more; the sleeper holds about 6 MB.
- The sleeper shows "💤 <name> is asleep · press Enter to wake". Enter wakes the agent in the same terminal, on the same account, in the same conversation. The sleeper's process becomes the agent, so nothing of it stays behind.
- A message wakes it too. Text typed or pasted into the sleeper, which is how `hc send` delivers a message, goes to the agent as its first prompt. A message sent to a sleeping agent is not lost.
- `cswap herdr wake <terminal>` wakes it from outside. Ctrl+C in the sleeper leaves it stopped and prints the line that starts it by hand.
- Sleep refuses an agent in a turn, one waiting for your answer, one with sub-agents or helpers at work, and one whose conversation cswap cannot tell. It says why.
- A sleeping terminal carries the herdr label `cswap.asleep`, set to the time it fell asleep.
- `cswap herdr ls` lists sleeping agents, with `"asleep": true` in its JSON. `info`, `switch` and `restart` on a sleeping agent say to wake it first.

### Sleep in the herdr layout

- A sleeping agent keeps its row, dimmed, with 💤 and how long it has slept. A click wakes it and shows it.
- The agent menu has **Sleep** or **Wake** after Restart agent. Sleep is off, with the reason, while the agent is in a turn, needs you, or has sub-agents at work.
- The layout puts idle agents to sleep after the timer in Settings, one at a time. It never picks the focused agent, one shown on screen, or a sub-agent.
- After herdr was stopped, the saved agents come back asleep when the setting says so. The restore dialog has a **Back asleep** switch.

### Save and restore know about sleep

- A save writes sleeping agents down as asleep, and a restore brings them back asleep.
- `cswap herdr restore --asleep` brings every saved agent back asleep, so nothing loads until it is woken.
- An automatic save counts a sleeping agent as back, so saving goes on after a restore that brought agents back asleep.

### Settings

- **herdr sleep after**: how long an agent may sit idle before the cswap layout puts it to sleep. Off, 15 or 30 minutes, 1 or 2 hours. 30 minutes unless changed.
- **herdr restores asleep**: after a stop of herdr, the saved agents come back asleep. On unless changed.
- Both sit with **herdr save every** on the Settings page, under Shell. `cswap herdr sleep-policy --json` prints them, and `cswap herdr save --json` carries them as `sleep`, for the layout to read.

### Also in this release

- The agent menu has **Open as**: side peek, center peek or full page, for that agent.
- ✕ on a sleeping or waking agent hides it, as it does for an awake one. ✕ on a shell with sub-agents running closes nothing and says why.
- Nothing moves the last pane of a space, or an agent to another machine.
- Sleep works on Linux only for now. On other systems `sleep` and `restore --asleep` say so.
- An install or update that fails now says so, instead of showing the old version as a success.
- `cswap setup --agents` asks before each install, unless `--yes` or `--server` is given.

## 1.9.0

### Link every agent in one go

- `cswap instructions sync` brings everything in step at once. It makes the main file if there is none, from an agent's file or from the backup copy. It makes the folder of an installed agent that has none, links every agent that does not read the main file, and syncs their accounts.
- In the dashboard, press `s` on the Instructions page. It shows what it will do, line by line, and asks first.
- Files in the way move to `~/.cswap/parked/instructions/` as before. Nothing is deleted.
- An agent whose own copy is newer than the main file is left alone, because which text to keep is your choice. Choose on its row, or with `take` or `repair`.

### Agents with no folder yet

- An agent that is installed but has never run has no `~/.codex` or `~/.gemini`, so it would start without your instructions. The Instructions page shows it as "no folder yet", and Enter makes the folder and links the file.
- `cswap instructions share <agent> --create` does the same for one agent.
- cswap makes no folder for an agent that is not installed: an empty folder would list a root login that cannot start. Those show as "not installed".

### Health

- When more than one agent does not read the main file, one line offers to link them all. Press Enter on it.
- An agent that keeps a file of its own, has no instruction file, or has no folder gets a note of its own. Enter links it after you confirm.
- Before anything is set up, a note offers to share one file across the agents.
- These are notes, not warnings. Health still warns, as before, when a sharing agent's link was saved over or the main file is gone.

## 1.8.0

### One instruction file for every agent

- `cswap instructions setup` makes `~/.cswap/instructions.md` from your `~/.claude/CLAUDE.md` (or `--from <file>`). Then `~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and `~/.gemini/AGENTS.md` become links to it. Grok Build reads Claude Code's file, so it follows. Accounts follow their agent's file through sync.
- Nothing is deleted. Each file that was in the way moves to `~/.cswap/parked/instructions/` first.
- A backup copy, `~/.cswap/instructions.backup.md`, follows the main file. If the main file is lost, `cswap instructions restore` brings it back.
- Sharing is set per agent. `cswap instructions unshare codex` gives Codex a plain copy, and `share codex` links it again.
- Some editors save over a link with a plain file. When that happens, `cswap instructions repair` puts the link back and parks the copy. `cswap instructions take <agent>` makes that copy the main file instead, and parks the old one.

### An Instructions page

- A new dashboard page after Sync, on the `I` key. It shows the main file in colour: headings, lists, code and tables. It also shows the file's size, when it changed, and how much of Codex's 32 KiB budget is left.
- Below the file come each agent and its accounts, and whether each one reads the main file. Enter on the file opens all of it in a reader that scrolls.
- Enter on an agent lists what you can do: share, stop sharing, put the link back, or use its copy as the main file. Each choice asks you to confirm first. `R` puts a link back.
- The page is view only. Edit the file in your own editor.
- Health warns when a sharing agent reads a copy instead of the link, when the main file is gone, and when the file comes near Codex's budget. Press Enter on the warning to fix it.

This is the one place cswap writes into an agent's own folder, and only into the instruction file of an agent you share it with.

## 1.7.1

### Clearer permission pickers

- Each option now shows the agent's own name for it beside cswap's, as the agent's status line or permission menu shows it. Examples are Claude Code's `⏵⏵ bypass permissions on` and Codex's `Full Access`.
- The details under the list explain each option in plain words and show the exact flags cswap adds, such as `--dangerously-bypass-approvals-and-sandbox`.
- Five colours instead of three. Green can only read, blue asks you, purple writes on its own within limits, marigold has a model review its requests, and red runs unchecked.
- "Needs sandbox" is now a short **SB** tag, explained in the legend.

### More choices

- Codex has its own permission presets in the list: Read Only, Ask for approval and Full Access, next to Approve for me. Each one sets Codex's approval rule and its sandbox together, as Codex's `/permissions` menu does.
- Claude Code has **Manual, bypass on Shift+Tab** (`--allow-dangerously-skip-permissions`). It starts asking as usual, and lets you switch to bypass permissions during the session.

### Repair from Health

- An account that keeps its own copy of a shared file shows a warning on the Health page. Press Enter on it to repair the account, as `cswap sync --repair` does. Its own copies move to `~/.cswap/parked/` and are replaced by links, after you confirm. The Sync page's `R` key does the same.

Settings saved by 1.7.0 keep their meaning, and their launches pass the same flags.

## 1.7.0

### A Permissions tab in Settings

- Folder trust, start mode and sandbox for each agent now have their own tab, **Settings → Permissions**, grouped by agent. They are no longer on the Harness tab.
- Press Enter or click **Start in** or **Sandbox** to open a picker that lists every option the agent has, one per line.
- A coloured dot shows how much each option lets the agent do without asking:
  - **Green**: it asks first, or it can only read.
  - **Yellow**: it acts on its own within limits. It may edit files, work inside a sandbox, or have a model review each request.
  - **Red**: it runs with no checks at all.
- An **AI** tag marks the modes where a model reviews requests: Claude Code's Auto, Codex's automatic approval review and Grok's Auto.
- A box under the list explains the highlighted option. Arrow keys, `j`/`k` or the mouse move the highlight without saving. Enter, or a click on the highlighted option, saves it. Esc closes the picker unchanged.

### "Agent default" shows what that means

- "Agent default" now names the value the agent will use, such as **Agent default · Manual**. cswap reads it from the agent's own config files for each cswap account and for your own login. It never opens login files.
- It says **differs by account** when your accounts disagree, and **unknown** when a config file can't be read, rather than guessing.
- It finds config files the way the launcher does, including `CODEX_HOME`, `CLAUDE_CONFIG_DIR` and `GROK_HOME`. It respects Claude Code's `disableAutoMode`, and it shows a `GROK_SANDBOX` set in your shell apart from your saved choice.
- A project's own settings can still change the mode an agent starts in.

### Modes that need a sandbox

- Antigravity's Auto is marked **Needs sandbox**. Choosing it turns Antigravity's sandbox on, and the Sandbox picker won't offer Off while Auto is chosen.
- Codex's Bypass and automatic approval review each set their own sandbox. The Sandbox row shows the sandbox Codex will really use, and your saved sandbox choice comes back when you pick another mode.
- Antigravity's sandbox shows as **On (if supported)**. On Ubuntu, AppArmor blocks the user namespaces it needs by default. Antigravity then quietly runs Auto as manual mode. Its log names the fix: an AppArmor profile that lets `agy` create user namespaces.

### Fixes

- A click made just as a picker opens or closes no longer lands on the page behind it. Before, such a click could turn on folder trust.
- Long Codex permission profile names keep their start and end visible, including names with emoji or tabs.

Launches are unchanged. Saved settings pass the same flags as in 1.6.0, and 1.6.0 can read settings saved by 1.7.0.

## 1.6.0

### Antigravity is a full agent now

- Antigravity is no longer marked experimental.
- Every model group shows its own limits. Gemini and the Claude & GPT group (Claude Opus, Claude Sonnet) each show a weekly and a five-hour limit, on the Usage page, on each account's card and in `cswap usage`.
- Each account lists which models are in each group. Press `m` on the Accounts or Usage page to see the lists in full.
- A limit that has not started yet shows as unused, with no reset time.
- Auto-pick and the "use next" suggestion go by Gemini's limits. A full Claude & GPT group no longer stops cswap from picking that account for Gemini work.
- herdr switch, restart, save and restore resume an Antigravity conversation by its ID.
- Antigravity has no spare resets and doesn't report its plan to command-line tools, so cswap shows neither.

### Session defaults for every agent

New rows for each agent under **Settings → Harness** on the dashboard. All of them are off unless you turn them on, so a launch is unchanged until you do.

- **Start in**: the permission mode a session starts in, such as accept edits, auto, plan, or skip all checks. The modes that turn checks off say so.
- **Sandbox**: the sandbox a session runs in, where the agent has one. For Codex that is read-only, workspace-write or full access. Antigravity and Grok have their own sandboxes, and Claude Code gets one through its session settings.
- **Trust the folder it starts in**: the agent no longer stops to ask whether it may trust a new folder, such as a fresh worktree. This matters for agents that herdr starts with a task, which used to wait on that question. Turn it on only if you trust what is in any folder you start that agent in.
  - Claude Code saves the trust in the cswap account it starts on. Claude's root login is left alone.
  - Codex, Antigravity and Grok get it for that session only, so cswap writes nothing into `~/.codex`, `~/.gemini` or `~/.grok`.

A flag you type yourself always wins over a default. Agent subcommands such as `codex login` or `agy models` get no defaults. herdr keeps a session's mode and sandbox when it switches, restarts or restores it.

### Sturdier

- One account file that cswap can't read no longer stops every agent from starting. cswap skips that account with a warning, and every other account and agent still starts.
- A cswap version that meets a limit type it doesn't know yet, such as one written by a newer cswap, reads it as a plain limit instead of failing. 1.6.0 also saves its new limits in a form 1.5 can read.
- Settings files that cswap merges for a session are written privately (mode 0600) and passed by path, so their contents never show in a process list or in herdr's save. Files older than 30 days are cleaned up.
