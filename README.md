# Rusty Network

![Rusty Network](docs/images/banner.svg)

[Download the latest Windows release](https://github.com/rusty-win-tools/Network/releases/latest). Extract the ZIP for your PC (x64 or ARM64) and open `Network.exe`.

Rusty Network reads this PC's Windows connectivity status and interface counters. **It makes no online check on startup, when refreshing, or on a timer.** Windows may perform its own connectivity checks independently.

## Diagnose a connection

1. **Overview** shows the best connectivity level Windows reports for IPv4 and IPv6 through Network List Manager / NCSI. A local network connection does not imply internet access. An unavailable Windows status is not counted as an outage.
2. Choose an adapter above **Live traffic**. Hover over the plot for times and rates. Automatic selection favors a connected interface with a configured gateway, then hardware. It is a viewing preference, not the default route.
3. **Adapters** compares Ethernet, Wi-Fi and other interfaces. Select a row to inspect negotiated receive/send speeds, MTU, cumulative errors and discards. **Show addresses** reveals local IPs and prefix lengths, configured gateways and DNS servers. These are Windows settings, not tests of those addresses.
4. **History** shows up to 64 observed periods without Windows-reported internet access, and the last 60 rounds of finished or cancelled online checks. Expand a round for its phase results. History lasts only while the app is open.
5. **Report** freezes a text preview. Choose **Update preview** for a new snapshot. Copy it to the clipboard or use **Save as** to write a new UTF-8 `.txt` file. Existing files are not replaced.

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

The app does not scan for devices or Wi-Fi networks, inspect packets, read credentials, probe arbitrary hosts or change networking settings. It does not record SSIDs, MAC addresses, returned page content or redirect destinations. Only appearance preferences and the running-instance lock are kept under `%LOCALAPPDATA%\Network`; reports are saved only where you choose.

## Keyboard

| Shortcut | Action |
| --- | --- |
| Ctrl+1 through Ctrl+5 | Overview, Adapters, Online checks, History, Report |
| Ctrl+B | Toggle the sidebar |
| F5 | Refresh local Windows readings only |
| Ctrl+R | Review online requests; does not run them |
| Esc | Dismiss the confirmation or stop running checks |
| Ctrl+Shift+C / Ctrl+S | Copy / save the frozen preview on Report |

## Build and test

Use Windows 10 or 11, current stable Rust with the MSVC toolchain, Visual Studio C++ Build Tools and a Windows SDK including the resource compiler. The UI is the vendored `pulse_ui` crate (eframe/egui). The app uses Windows IP Helper, Native Wi-Fi and COM, `reqwest` with native TLS, Tokio, `chrono` and the `rfd` Windows save dialog. No separate service, runtime account or API key is required.

```powershell
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
```

The release script builds the native architecture by default; `-Architecture x64` or `-Architecture arm64` selects a target with the corresponding Rust and MSVC components installed. Tests use synthetic Windows records, scripted timing and cancellation, in-memory responses, a loopback-only HTTP fixture and a disposable synthetic report. They do not query the PC's network configuration or contact the published destinations.
