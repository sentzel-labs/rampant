# Incoming GitHub issues

Rampant-specific verification rules for GitHub issues, used alongside
`AGENTS.md` and the `maintainer-review` skill:

- **Linux proof:** run Linux-specific checks with `RROUTE=1` and verify the
  execution host in `target/check-logs/` so an automatic macOS fallback never
  counts as Linux verification.
- **Headless TUI checks:** `scripts/demo-tui` runs `rampant-tui --headless`,
  drawn into ratatui's `TestBackend` with no terminal. Reproduce UI issues with
  a scenario in `scripts/tui_scenarios/` (see `dev/ui.md`), and flag what
  depends on a particular terminal emulator (graphics protocols, OSC 9/777,
  key encodings) as a manual check in that terminal.
- **Schema & protocol:** test DB migrations against a populated database
  created at the previous `user_version` in a scratch channel, and run
  `scripts/upgrade-test` for protocol bumps. Only one active branch should
  bump `rampant_protocol::PROTOCOL` at a time.
