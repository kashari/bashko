---
description: Work on one phase of PLAN.md
argument-hint: <phase number>
---

Work on Phase $ARGUMENTS of `PLAN.md`.

1. Read `PLAN.md` sections 1 and 2, then Phase $ARGUMENTS. Read the parts of `AGENTS.md` it touches.
2. Check `git status` and that the previous phase's Gate is met. If something is unfinished, say so
   and ask before continuing.
3. Create a branch named `phase-$ARGUMENTS`, or continue on it.
4. Show a short plan: the unticked items, the files you expect to change, and anything only the user
   can do, such as testing on a real machine. Wait for approval.
5. Do the items in order, with a small commit for each. Run the relevant checks before every commit.
6. Tick finished items in `PLAN.md`. Leave untested ones unticked with a short note.
7. Stop at the Gate. Report what works, what failed, what was not tested and what the user should
   try. Do not start the next phase, push or tag.
