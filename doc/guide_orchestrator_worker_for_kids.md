# The Orchestrator Helper — A Guide Even A Ten-Year-Old Can Follow

This guide explains the **orchestrator worker** in kogwistar-llm-wiki. You do
not need to know how a knowledge graph works. You only need to know how to
copy commands.

## The story

Imagine your library (the wiki) has two helpers:

- **The Parser** reads a book and writes little note cards.
- **The Curator** connects note cards with string so ideas link together.

Sometimes the Parser gets stuck. Sometimes a book is only half-read. Sometimes
someone asks the library a question and the cards cannot answer it.

Nobody used to notice. The **Orchestrator** is a new helper whose only job is
to *look around* and say: "Hey Parser, this book is stuck — try again. Hey
Curator, these cards should be connected."

The Orchestrator never reads books itself. It only writes to-do notes for the
other helpers. That is why it is safe: it cannot break anything.

## Is it turned on?

By default it is **OFF**. Your library behaves exactly like before until you
turn it on.

## How to turn it on (two ways)

### Way 1 — before starting the server (environment variable)

Add this line before you start:

```powershell
$env:LLM_WIKI_MAINTENANCE_ORCHESTRATOR_ENABLED = "1"
```

Then start your server as usual. To turn it off again, delete that line or set
it to `"0"`.

### Way 2 — while the server is already running (no restart needed)

Open the control file in your data directory, usually called `control.json`,
and change:

```json
{
  "orchestrator_enabled": true
}
```

Save the file. The daemon checks the file every few seconds, so it notices by
itself. No restart, no shutdown.

## What knobs can you turn?

You almost never need to change these. The defaults are safe.

| Name | What it does | Default |
|---|---|---|
| `orchestrator_enabled` | On/off switch | `false` |
| `orchestrator_interval_seconds` | How often to look around (seconds) | `900` (15 minutes) |
| `orchestrator_max_tasks_per_cycle` | Most to-do notes per look-around | `5` |
| `orchestrator_min_parse_coverage` | Below this fraction of a book read, ask for more | `0.6` |
| `orchestrator_max_llm_calls_per_task` | Most AI calls one to-do may use | `8` |
| `orchestrator_task_time_limit_seconds` | Longest one to-do may run | `600` (10 minutes) |

Every knob also has an environment-variable twin named like
`LLM_WIKI_MAINTENANCE_ORCHESTRATOR_<NAME_IN_CAPS>`, used at startup.

## What does the Orchestrator actually do?

Every 15 minutes (by default) it checks three things:

1. **Stuck books.** If a book's reading session failed or needs review, it
   writes the Parser a to-do: "read this book again" — with a limit on AI
   calls and time.
2. **Half-read books.** If a book was read but less than 60% of its text made
   it into notes, it writes a to-do to re-read just the missing part.
3. **Unanswerable questions.** If people kept asking questions the cards
   cannot answer, it writes the Curator a to-do: "connect these cards".

Then it goes back to sleep. It never touches the graph itself.

## How do I know it is working?

Look at the maintenance job queue. You will see jobs named
`document_orchestrator_triage`. When one runs, it may create child jobs named
`document_parse_graph`, `document_reparse_region`, or
`document_propose_crosslinks`. Each child job's payload contains
`orchestrator_reason` (why it exists) and `orchestrator_prompt_guidance`
(the instruction for the helper that picks it up).

If the Orchestrator looks around and finds nothing to do, it simply goes away
quietly. No jobs, no noise. That is normal and good.

## How do I turn it off in an emergency?

Set `orchestrator_enabled` back to `false` in `control.json`, or stop the
daemon. Any to-do notes it already wrote are ordinary jobs — the helpers
finish or abandon them like any other job. Nothing breaks.

## One-sentence summary

The Orchestrator is a polite night watchman: it walks around, notices stuck
work, writes small to-do notes with limits, and never does the work itself.
