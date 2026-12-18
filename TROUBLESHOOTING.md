# Chromium display and proxy reference

## Proxy and MCP troubleshooting

SBX normally supplies `HTTP_PROXY`, `HTTPS_PROXY`, and its proxy certificate authority (CA), usually at `/usr/local/share/ca-certificates/proxy-ca.crt` inside the guest. Chromium uses that proxy and imports the current CA into the guest's `~/.pki/nssdb`, preserving credential injection and HTTP request rules. The default `auto` mode requires the proxy when proxy variables are configured; invalid proxy or CA inputs then prevent startup or attachment. A sandbox CA without proxy variables also causes an error. An environment with neither proxy inputs nor sandbox CA runs direct. Explicit `SBX_PROXY_MODE=proxy` always requires the proxy. To require the proxy, run this in the sandbox shell with SBX's supplied inputs intact:

```sh
SBX_PROXY_MODE=proxy sbx-chrome restart
```

A caller requiring the proxy refuses to reuse a managed browser whose recorded launch is direct, unknown, or different. Compatible reuse requires the same proxy endpoint, CA, and exact applied `NO_PROXY` bypass-list text, including the launcher's local-address additions. `auto` with configured proxy inputs and explicit `proxy` can reuse the same compatible proxied launch. A refusal keeps the browser and profile intact; there is no automatic restart. A deliberate restart with valid inputs applies the caller's settings. Invalid restart inputs preserve the existing browser, and `sbx-chrome stop` remains available.

Each process has its own environment: terminal exports do not update a running browser, agent, or MCP server. The MCP server attaches to a compatible managed shared browser, or starts one using its own environment when none is running. `sbx-chrome restart` changes only the managed browser's launch environment. To change what a running agent or MCP server sees, restart that process with the intended environment too; terminal exports alone cannot repair its stale configuration.

Run `sbx-chrome diag` in the sandbox shell, even with Chromium stopped. It reads only its own invocation environment, not the environment of a separate running agent or MCP server. `proxyCallerEnvironment` describes that invocation's configuration; `proxyRunningBrowser` describes the recorded browser launch and whether it matches the caller. These are configuration records, not an attestation of live network traffic. Diagnostics omit proxy URLs and credentials.

Use `SBX_PROXY_MODE=direct` only for a user-requested bypass, and restart to switch an existing browser. Direct mode loses credential injection and HTTP request rules; network-level sandbox restrictions remain. Proxy injection does not keep website passwords, login cookies, or other browser-profile data out of the guest or hide them from its same-user agent.

### What each agent passes to the MCP server

An agent launches `sbx-browser-mcp` using the environment available to that agent, subject to its MCP forwarding rules. When the server starts Chromium, its launch settings come from that environment. An existing browser keeps its launch settings. When `sbx-browser-mcp` requires the proxy, it checks that the recorded proxy endpoint, CA and applied `NO_PROXY` list match its current configuration before attaching, and refuses attachment if they differ; attachment does not change the running browser's environment. Starting the browser manually cannot repair missing MCP variables, because the server validates its own configuration before attaching.

The relevant settings are `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, `NO_PROXY` (and their lowercase forms), `SSL_CERT_FILE`, `PROXY_CA_CERT_B64`, `SBX_PROXY_CA_FILE`, `SBX_PROXY_MODE`, `WAYLAND_DISPLAY`, `DISPLAY`, `XDG_RUNTIME_DIR`, `SBX_WAYLAND_SOCKET`, `SBX_CHROME_HEADLESS`, `SBX_CHROME_DISABLE_GPU`, and `CHROME_REMOTE_DEBUGGING_PORT`. Each client decides what its MCP child inherits. In Codex, the Chromium kit configures the `env_vars` forwarding list in the guest user-level `config.toml` with these names, without writing their values. In default `SBX_PROXY_MODE=auto`, a sandbox CA indicates that a proxy is expected; missing proxy variables then cause startup or attachment to be refused. The error `no proxy variable reached the browser` indicates that required proxy settings did not reach the MCP server. Configured proxy use also requires a current valid CA source; missing or invalid trust causes refusal, not a direct connection. To change an agent or MCP server's environment, relaunch that process from the intended guest environment. Use `sbx-chrome restart` from the intended guest environment to change the browser's launch settings; it preserves the browser profile.


- **Codex 0.166.0.** Codex starts stdio MCP servers with a filtered environment. Its core names and CA-bundle paths are retained, while additional names must be listed in the server's `env_vars`. New kit-managed entries include the list. Chromium kit releases 2.0.0 through 2.0.2 generated entries without it. For a supported entry using the kit's managed server command, `sbx-browser-register` adds missing names while retaining other settings and user-added names. It runs during creation and each boot, and you can run `sbx-browser-register` with no arguments from any directory in the sandbox shell. It uses the guest user's home and `CODEX_HOME` if set. Complex or uncertain entries, including an entry running a different command, are preserved. If the helper prints names to add, review its guidance rather than assuming the registration changed. Restart a running Codex session after updating its registration, because it has already read its configuration.
- **Claude Code 2.1.318.** By default, MCP servers inherit the agent's full environment. With `CLAUDE_CODE_MCP_ALLOWLIST_ENV=1`, the probe found that the required proxy and browser-control names were not forwarded; the kit does not override this setting. Missing proxy variables with the sandbox CA present cause refusal.
- **OpenCode 1.19.5.** Its MCP child inherits the agent's full environment.
- **Gemini CLI 0.67.0.** Its credential-name filtering removes `SSL_CERT_FILE` and `PROXY_CA_CERT_B64`; the probe retained the proxy variables. The browser launcher used by `sbx-browser-mcp` can still discover the sandbox CA in `/usr/local/share/ca-certificates/proxy-ca.crt` or the SBX-marked CA block in `/etc/ssl/certs/ca-certificates.crt`. If the environment's only CA source was the filtered `PROXY_CA_CERT_B64`, startup is refused. That customized environment needs the CA provisioned through a source the server can read; the kit does not bypass trust checks. Gemini also requires a trusted folder for user-level stdio MCP servers. The kit does not override either policy.
- **Cursor.** MCP environment inheritance was not tested for this change, and Cursor's documentation does not establish the required forwarding behavior. A missing-variable error means the required proxy environment did not reach MCP; inspect both the agent's launch environment and its MCP forwarding configuration.

Do not switch to direct mode (bypassing the proxy) to work around missing proxy variables. A compatible already-running browser can be reused, but it cannot supply missing configuration to the MCP server.

## Display and session recovery

`sbx-chrome` probes Wayland registry globals for `wl_compositor` and
`xdg_wm_base`. A clipboard-only socket is not a display. A unique compositor
wins; multiple compositors require a valid ambient `WAYLAND_DISPLAY` or strict
`SBX_WAYLAND_SOCKET=/path/to/socket`. A relative override resolves under
`XDG_RUNTIME_DIR` (default `/run/display`). Missing/stale/clipboard-only overrides
fail. With no compositor, local X11 requires its socket; otherwise the browser
runs headless. `SBX_CHROME_HEADLESS=1` always forces headless. One-shot
`sbx-chromium --headless` and version queries bypass display selection.

`sbx-chrome diag` reports safe display/session metadata and CDP target count,
without page URLs, titles, or profile contents. Lifecycle operations serialize
per canonical profile using Linux abstract Unix sockets, automatically released
on process death. A live profile owner or foreign CDP listener is never killed
or clobbered. `restart [URL]` waits for graceful shutdown and retains the profile;
the existing MCP connection reconnects. Browser logs may contain browsing data:
inspect locally only when needed, never export them as safe diagnostics.

## WebMCP

WebMCP lets a page publish tools for agents. Chromium 156 exposes it as
`document.modelContext` (the draft spec says `navigator.modelContext`; feature-
detect both), and only with `--enable-features=WebMCP`, which the kit's
launcher passes. Run this example in your page's JavaScript.

```js
(navigator.modelContext || document.modelContext).registerTool({
  name: 'add',
  description: 'Adds two numbers',
  inputSchema: { type: 'object', properties: { a: { type: 'number' }, b: { type: 'number' } } },
  execute: async ({ a, b }) => ({ content: [{ type: 'text', text: String(a + b) }] }),
});
```

The MCP server runs with `--categoryExperimentalWebmcp=true`, so after `navigate_page` the agent can call
`list_webmcp_tools` and `execute_webmcp_tool`.
