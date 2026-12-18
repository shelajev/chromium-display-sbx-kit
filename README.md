# Run Chromium in Docker Sandboxes

Give your agent a browser with its own profile while keeping your everyday tabs and logins separate. This kit installs Chromium inside a Docker Sandbox. Choose whether the agent gets browser tools when you create the sandbox.

| Kit argument | What you get |
|---|---|
| `--kit-arg automation=off` | A browser for you with a detachable window on Wayland. The kit gives the agent no browser tools. |
| `--kit-arg automation=agent` | A shared browser. The agent can use Chrome DevTools MCP to read and interact with the tabs you see. This is the default. |
| `--kit-arg automation=advanced` | The same agent tools with a detachable window on Wayland. Chromium starts out of sight. You can bring it back when you need it. |

## Start a browser with Codex

You'll need [Docker Sandboxes](https://docs.docker.com/ai/sandboxes/) with Display support, the `sbx` command on your computer and a [Codex login](https://developers.openai.com/codex/auth/). This example starts a shared browser with its own profile. For a browser you use on your own, change `agent` to `off`. The advanced example has its own command below. The mode is set at creation. Use a fresh name for each sandbox and substitute that name in later commands.

```sh
sbx create codex --name browser --display \
  --kit docker.io/olegselajev241/sbx-chromium-display:2.2.5 \
  --kit-arg automation=agent

sbx run --name browser
```

Codex starts in your terminal. In `off` and `agent` modes, Chromium opens on your desktop. In a second terminal, run `sbx exec browser sbx-chrome automation` to check the selected mode. This example prints `agent` unless you selected `off`.

In `agent` mode, ask Codex which tabs are open. Check its answer against the window. If a site fails to load, check [which sites the sandbox can reach](#can-i-open-any-website). Sign in yourself and keep passwords and verification codes out of chat. The agent can use the permissions available in that browser session.

In `off` mode, you handle all browsing. On a sandbox Wayland display, the agent can run `sbx-chrome start`, `sbx-chrome show` and `sbx-chrome hide` for you. Hiding the window keeps your tabs open. The kit skips browser tool registration and starts Chromium without a remote debugging port. The agent still has shell access inside the sandbox and can run other software.

## Copy and paste in all three modes

Docker Sandboxes 0.56 disables clipboard sharing by default. The [clipboard settings](https://docs.docker.com/ai/sandboxes/configuration/settings/) apply to all local sandboxes, including running ones. Run these commands on your computer and enable only the direction you need. Give the Chromium window focus before copying or pasting plain text.

| Direction | Check | Enable |
|---|---|---|
| Paste from your computer into Chromium | `sbx settings get clipboard.textPaste` | `sbx settings set clipboard.textPaste true` |
| Let sandbox processes copy text to your computer | `sbx settings get clipboard.textCopy` | `sbx settings set clipboard.textCopy true` |

To turn either setting off, use `false` in place of `true`.

## Window controls in off and advanced modes

In `off` and `advanced`, Chromium runs on a private display inside the sandbox. This display uses Wayland, even when your computer is a Mac. An experimental bridge shows the browser window on your desktop. In `off` it starts visible. In `advanced` it starts hidden. The default `agent` mode opens a regular window without the bridge. In that mode, keep the window open to preserve your live tabs. Closing it can end the browser session.

We tested the bridge on macOS. Other host platforms are unverified. To try `advanced`, run the following commands on your computer.

```sh
sbx create codex --name browser-adv --display \
  --kit docker.io/olegselajev241/sbx-chromium-display:2.2.5 \
  --kit-arg automation=advanced

sbx run --name browser-adv
```

Ask Codex to show the browser or run `sbx exec browser-adv sbx-chrome show` in a second terminal. Type a few words in the address bar. Press the red close button on the outer Mac window, then show the browser again the same way. Your text should still be there.

Closing the outer window leaves Chromium running in the sandbox. In `advanced`, the agent can continue to use its browser tools. Closing a tab inside Chromium still closes that tab.

Ask Codex to hide the window and continue the current task or run `sbx exec browser-adv sbx-chrome hide`. Check the window with `sbx exec browser-adv sbx-chrome display-status`. A visible window reports `attached` and a dismissed one reports `hidden`. Stopping the sandbox ends the live session.

In `off` and `advanced` modes, the display bridge shows one Chromium window at a time. When a separate sign-in window opens, the bridge switches to it and gives it keyboard focus. Closing that sign-in window returns focus to the previous window. Some keyboard layouts may map keys differently.

## Can I open any website?

For the advanced sandbox, substitute `browser-adv` for `browser`. With the default network policy, SBX blocks connections unless an allow rule covers them. Existing rules depend on your installation and selected kits. This browser kit adds no destinations. From another terminal on your computer, check a site with `sbx policy check network --sandbox browser example.com:443`. Substitute the site you want to open.

If a site fails to load, open a second terminal on your computer and run `sbx policy log browser --type network` to see which connections SBX blocked.

If you trust a blocked site and need it for this task, run `sbx policy allow network --sandbox browser HOSTNAME:443` in that terminal. Replace HOSTNAME with the exact site name. This lets every process in that sandbox reach the site.

## Browser tools in agent and advanced modes

These modes register Chrome DevTools MCP for supported agents, including Claude Code, Codex, Gemini CLI, Cursor and OpenCode. Ask your agent to open a page or run a command in the sandbox shell.

To open a sandbox shell, run `sbx exec -it browser bash` in a second terminal on your computer. Replace `browser` with your sandbox name. Run the following commands inside that shell.

| Command | What |
| --- | --- |
| `sbx-chrome` | start the shared browser if needed (headed with a display) |
| `sbx-chrome <url>` | open a URL in a new tab |
| `sbx-chrome status \| stop \| restart` | manage it |
| `chromium --headless --screenshot=out.png <url>` | one-shot runs, separate from the shared browser |
| `sbx-chrome diag` | check the display and proxy settings |
| `sbx-browser-register` | re-add or upgrade the MCP entry in installed agents' configs |

The shared browser listens on `127.0.0.1:9222`
(`CHROME_REMOTE_DEBUGGING_PORT`), keeps its profile in
`~/.config/sbx-chromium/profile` and logs to
`~/.local/state/sbx-chromium/chrome.log`. The MCP server starts the browser on
demand. In `agent` mode this can start a new session after you close Chromium. In `advanced`, closing the outer window keeps the same tabs running.

For tools that a web page provides to the agent, see the [WebMCP example](TROUBLESHOOTING.md#webmcp).

## Connect another agent

The kit bundles Node and Chrome DevTools MCP. In `agent` and `advanced` modes, the kit checks for Claude Code, Codex, Gemini CLI, Cursor Agent and OpenCode during setup and at startup. If you install one later, run `sbx-browser-register` in the sandbox and restart your agent.

For Antigravity, run `agy mcp list` in the sandbox. If `chrome-devtools` is missing, run the following command there.

```sh
agy mcp add chrome-devtools /opt/sbx-chromium/bin/sbx-browser-mcp
```

Other clients that support stdio MCP can use the same executable as their server command. The client must run inside the sandbox. For proxy errors, check the [client environment settings](TROUBLESHOOTING.md#what-each-agent-passes-to-the-mcp-server).

## Troubleshooting

If the browser fails to start or the agent cannot connect, run `sbx-chrome diag` in the sandbox shell. It checks the display and proxy settings without printing URLs or credentials. Browser logs can contain private browsing data.

See the [display and proxy reference](TROUBLESHOOTING.md) for missing proxy variables, agent settings and display selection.

## Upgrading from Chromium kit 1.x

The old command needed a saved template with Claude baked in:

```bash
# old — no longer needed
sbx run claude --display --template docker.io/olegselajev241/sbx-chromium-claude:latest \
  --kit docker.io/olegselajev241/sbx-chromium-display:latest ...
```

Drop `--template`: the browser is in the kit now, so you get the agent
workload's current version and the kit's layers are cached like any image —
nothing is installed while the sandbox comes up.

Two other changes:

- **Playwright MCP and SLICC are gone.** There is one browser and one MCP
  server. The chrome-devtools server covers navigation, input, snapshots,
  screenshots, network and console.
- **Nothing is written into your workspace.** The old template-based kit merged
  `chrome-devtools` and `playwright` entries into the workspace `.mcp.json` and
  appended a section to `CLAUDE.md` on every boot. Remove those from repos you
  used it in — a workspace `.mcp.json` entry overrides the user-level one this
  kit registers, and its `playwright` entry points at a config that no longer
  exists.

## Contributing

See [Maintaining the Chromium kit](MAINTAINING.md) for builds, tests, dependency updates and releases.

## License

Apache 2.0 for the kit itself. See [LICENSE](LICENSE); the shipped components'
licences are listed in the descriptor and their notices are under
`/opt/sbx-chromium/share/doc`.
