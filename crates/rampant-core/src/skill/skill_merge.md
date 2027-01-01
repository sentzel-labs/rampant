# Merge the current Rampant worktree

When the user invokes `/merge`, merge the current branch into its local
base and remove the worktree. With `/merge --keep` or `/merge -k`, keep
the worktree, branch, agents and terminals. For a merge requested in prose,
follow the requested cleanup. When it is unspecified, remove the worktree if
another agent asked for the merge, and use `--keep` if the user did.

1. Find the current worktree by path in the list below. Read its branch
   and base. If it is the main worktree or has a detached HEAD, stop
   before staging or committing anything.

   ```sh
   rampant worktree list --json
   ```
2. Check `git status --porcelain`. If there are changes, stage them with
   `git add -A`, review the staged diff and commit using the project's
   commit conventions.
3. Merge directly. Rely on the project's configured `pre_merge` hooks
   for merge checks. Don't run those checks separately.

   ```sh
   rampant worktree merge
   ```

   Add `--keep` if keeping the worktree and `--into <base>` if the
   request named a different base. Use `--keep-branch` if asked to
   remove the worktree but keep the branch.
   Leave the command running: it waits its turn behind other merges into
   the same branch, and rebases and runs the hooks again on its own if the
   base moves. If the user explicitly passed `--no-verify` or `-n`, use
   `--no-verify` only if the project permits it.
   Stopping the command, or letting it time out, cancels the merge unless
   it is already landing. Give it a timeout long enough for the hooks and
   the queue. Run it in the background only if a background command that
   ends starts a new turn for you, so that you hear of a failure. If a
   stopped merge landed anyway, Rampant tells you with your next prompt. Run
   the command again to merge, or to remove a worktree left behind.
4. If the merge fails, address the cause and retry step 3.

   - If a check fails, investigate it. For a genuine failure, fix it and
     commit the fix as in step 2.
   - If the merge is refused for reward-hacking signals (tests removed
     or skipped, checks silenced, protected paths changed), don't work
     around it. Undo the changes that weren't needed; for the rest, tell
     the user the worktree needs their approval to merge and stop.
   - If the merge reports rebase conflicts, nothing landed. Run
     `rampant worktree rebase` (`--onto <base>` for a named base), inspect the
     base branch's recent changes to each conflicting file, reconcile both
     branches' changes, stage the resolutions and run
     `git rebase --continue`. Ask for guidance if the intended result is
     unclear.

With `--keep`, briefly report what landed. Otherwise Rampant removes the worktree
when your turn ends: that stops its agents, closes its terminals and deletes
its branch. Rampant keeps a snapshot for 30 days.
