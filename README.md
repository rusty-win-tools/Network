<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Network: Check your connection, adapters and internet access"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Network</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Network/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Network/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Network/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Network/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#diagnose-a-connection">Diagnose a connection</a> &middot; <a href="#optional-online-checks">Optional online checks</a> &middot; <a href="#keyboard">Shortcuts</a> &middot; <a href="#privacy">Privacy</a> &middot; <a href="#build-and-test">Build</a> &middot; <a href="https://github.com/rusty-win-tools/Network/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Rusty Network reads this PC's Windows connectivity status and interface counters. **It makes no online check on startup, when refreshing, or on a timer.** Windows may perform its own connectivity checks independently.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Network/releases/latest/download/Network-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Network/releases/latest/download/Network-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Network/releases/latest/download/Network-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Network/releases/latest/download/Network-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Network** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Network.exe`. Keep `rusty-network-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Network.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Network-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Network/releases/latest/download/SHA256SUMS.txt) from the same release.

## Diagnose a connection

1. Start with **Overview → Connection diagnosis**. Read the headline, the Windows and optional check evidence, then **Next**. **View checks** opens the results and request description without contacting anyone.
2. Choose an adapter above **Live traffic**. Hover over the plot for times and rates. Automatic selection favors a connected interface with a configured gateway, then hardware. It is a viewing preference, not the default route.
3. **Adapters** compares Ethernet, Wi-Fi and other interfaces. Select a row to inspect negotiated receive/send speeds, MTU, cumulative errors and discards. **Show addresses** reveals local IPs and prefix lengths, configured gateways and DNS servers. These are Windows settings, not tests of those addresses.
4. **History** shows up to 64 observed periods without Windows-reported internet access, and the last 60 rounds of finished or cancelled online checks. Expand a round for its phase results. History lasts only while the app is open.
5. **Report** freezes a text preview, including the diagnosis at capture. Choose **Update preview** for a new snapshot. Copy it to the clipboard or use **Save as** to write a new UTF-8 `.txt` file. Existing files are not replaced.

### Read the connection diagnosis

The diagnosis is for **the whole PC**, not the adapter displayed under Live traffic. It interprets existing readings only. It never starts a request, changes a setting or selects a route.

- **Offline or unknown?** Windows reports its best connectivity level across IPv4 and IPv6 (Network List Manager / NCSI). If disconnected, check Wi-Fi, airplane mode or your cable. A connected adapter alone does not prove internet access. Missing Windows status isn't an outage. Samples over five seconds old are excluded; **F5** refreshes local readings only.
- **Weak Wi-Fi?** This describes a connected Wi-Fi adapter, not necessarily the one carrying your traffic. If you're using Wi-Fi, try moving closer to the router.
- **Name lookup or sign-in?** A failed lookup (DNS) can affect just the test name. A changed page, redirect or sign-in response may mean a network sign-in prompt or a filter. Check the Windows prompt only on a network you trust.
- **Conflicting results?** A secure reply (HTTPS), even an error status, means that one secure site answered at that time. It doesn't prove every app works. A failed test alone doesn't mean you're offline: a blocked site or a required proxy can also explain it.

Only the **last round of the latest fully finished batch** is considered, for up to two minutes from that round's start. A new batch, cancellation, partial result or old timestamp never falls back to an earlier success. A gap in Windows sampling or an observed change in connectivity status, connected adapters or their IP configuration also rules out earlier results. Not every network change is visible. **History** and the report's history section retain recorded outcomes separately.

### Interpreting local readings

- Windows status and adapter counters are sampled about once a second. IP configuration refreshes about every ten seconds, on link changes and on **F5**. A blocked or disabled Windows connectivity indicator can report no internet even when a site works.
- Traffic is the change in Windows byte counters divided by elapsed time, shown in decimal bits per second. The chart covers up to two minutes and breaks across counter resets, link changes and long sampling gaps. Link speed is not internet speed. Traffic can include LAN activity, and a VPN and its underlying adapter can count some of the same data.
- The Wi-Fi signal is driver-reported RSSI in dBm, normally sampled every three seconds. Less negative values are stronger. If Windows blocks access, check desktop app Location privacy or your organization's policy if appropriate, then press **F5**. Some drivers do not provide RSSI. Link and traffic readings do not need this signal.
- An outage starts at the first observed non-internet status, even if the app started offline. **Last seen** marks a missing sample or gap longer than five seconds; it does not imply recovery. Very short outages may be missed.

## Optional online checks

Open **Online checks**, choose **Once**, **3 rounds** or **5 rounds**, then **Review requests**. No request starts until you confirm. Each round has three timed phases:

| Phase | Request | What the result means |
| --- | --- | --- |
| DNS | Windows resolves `www.msftconnecttest.com` | System resolver time, possibly cached. If this fails, HTTP is skipped. |
| HTTP | `GET http://www.msftconnecttest.com/connecttest.txt` using the lookup result | Checks for status 200 and exactly `Microsoft Connect Test`. A redirect, changed text or 511 may indicate a sign-in page or filtering. No redirect is followed. |
| HTTPS | `HEAD https://www.microsoft.com/` | Independent lookup, connection, Windows TLS certificate verification and response headers. Runs even if the first lookup failed. A returned error status still demonstrates an HTTPS response. |

There is a five-second budget per phase and a two-second pause between rounds (15, 49 or 83 seconds total budget). **Stop checks** or **Esc** cancels remaining work. An in-flight Windows resolver call can finish in the background; a request already sent cannot be recalled. There is no continuous online monitoring.

The HTTPS median uses successful connections. Jitter is the mean absolute timing change between adjacent successful HTTPS rounds within the batch. Failures break the sequence. The trend plots rounds in order, not at wall-clock intervals. These are application request times, not ICMP ping, packet loss or a bandwidth benchmark.

Checks use the system route and direct requests without application proxies, authentication, cookies, redirects or automatic retries. A VPN, required proxy, DNS policy or blocked test domain can affect results. Your resolver can see the names, Microsoft can see the source IP, and the HTTP request is unencrypted. No adapter configuration or report is uploaded.

## Privacy

By default reports omit adapter names, descriptions, interface identifiers and all IP addresses. They retain timestamps, interface types, configuration counts, signal, counters, check outcomes and timings. You can explicitly include names, descriptions and IP configuration; **Copy report** and **Save as** then ask for confirmation. Leaving Report resets the option. Review before sharing, especially with clipboard history or synced folders.

The app does not scan for devices or Wi-Fi networks, inspect packets, read credentials, probe arbitrary hosts or change networking settings. It does not record SSIDs, MAC addresses, returned page content or redirect destinations. Appearance preferences, optional update settings and the running-instance lock are kept under `%LOCALAPPDATA%\Rusty\Network.WinUI`; reports are saved only where you choose.

## Keyboard

Use **Tab** or **Shift+Tab** to move between controls and **Enter** to activate a focused button. On Overview, **Ctrl+3**, **Ctrl+4** and **Ctrl+5** open the same destinations as **View checks**, **Outages** and **Preview report**.

| Shortcut | Action |
| --- | --- |
| Ctrl+1 through Ctrl+5 | Overview, Adapters, Online checks, History, Report |
| Ctrl+B | Toggle the sidebar |
| F5 | Refresh local Windows readings only |
| Ctrl+R | Review online requests; does not run them |
| Esc | Dismiss the confirmation or stop running checks |
| Ctrl+Shift+C / Ctrl+S | Copy / save the frozen preview on Report |

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Network.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyNetwork.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Network.exe` in the build output. Keep `rusty-network-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build and test

Use Windows 10 or 11, current stable Rust with the MSVC toolchain, Visual Studio C++ Build Tools and a Windows SDK including the resource compiler. The classic UI is the vendored `pulse_ui` crate (eframe/egui). The app uses Windows IP Helper, Native Wi-Fi and COM, `reqwest` with native TLS, Tokio, `chrono` and the `rfd` Windows save dialog. No separate service, runtime account or API key is required.

```powershell
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

The release script builds the native architecture by default; `-Architecture x64` or `-Architecture arm64` selects a target with the corresponding Rust and MSVC components installed. Tests use synthetic Windows records, scripted timing and cancellation, in-memory responses, a loopback-only HTTP fixture and a disposable synthetic report. They do not query the PC's network configuration or contact the published destinations.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
