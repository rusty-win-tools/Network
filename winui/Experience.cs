using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.Foundation;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record Sample(string Time, double Age, double? Rx, double? Tx);
    private sealed record Adapter(string Id, string Name, string Description, string Medium, string Link,
        string? Speed, uint Mtu, string? Signal, string Bytes, string Errors, string Discards,
        string? Receive, string? Send, Sample[] Samples, string? Peak, int? Dbm, bool Restricted, string? Config);
    private sealed record Period(string Start, string Initial, string End, string Duration);
    private sealed record Snapshot(Assessment Assessment, string Time, string Since, string? Protocol,
        int Connected, bool Available, string? Preferred, Adapter[] Adapters, Period[] Outages);

    private readonly DispatcherTimer networkTimer = new() { Interval = TimeSpan.FromSeconds(1) };
    private readonly ToggleSwitch monitor = new() { OnContent = "Live", OffContent = "Live", MinWidth = 88 };
    private readonly TextBlock status = Heading("Check this PC’s connection");
    private readonly TextBlock statusLine = Caption("Select Refresh or turn on Live to read local Windows counters.");
    private readonly TextBlock advice = Message("Refresh reads Windows only. Optional Microsoft checks always require a separate review.");
    private readonly ProgressBar reading = new() { Visibility = Visibility.Collapsed, IsIndeterminate = true };
    private readonly TextBlock lastReading = Caption("Not sampled yet");
    private readonly ComboBox adapterChoice = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly ListView adapters = new() { MaxHeight = 225, SelectionMode = ListViewSelectionMode.Single };
    private readonly TextBlock adapterEmpty = Message("Refresh to see the adapters on this PC.");
    private readonly TextBlock selectedName = Heading("");
    private readonly TextBlock counters = Message("");
    private readonly TextBlock signalNote = Message("");
    private readonly ProgressBar signalMeter = new() { Maximum = 100 };
    private readonly TextBlock reveal = Message("");
    private readonly StackPanel details = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly TextBlock receive = Heading("—");
    private readonly TextBlock send = Heading("—");
    private readonly TextBlock graphScale = Caption("Turn on Live for a two-minute history.");
    private readonly TextBlock linkSummary = Message("");
    private readonly TextBlock trafficTitle = Heading("Adapter traffic");
    private readonly Canvas graph = new() { Height = 104, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
    private readonly ToolTip sampleTip = new();
    private readonly StackPanel periods = new() { Spacing = 8 };
    private readonly TextBlock historyNote = Message("Start Live on Overview to record changes while the window is open.");
    private TextBlock[] adapterRows = [];
    private double chartSeconds = 120;
    private Snapshot? snapshot;
    private Adapter? current;
    private string? pinned;
    private bool changing, sampling, saving;
    private int revealVersion;

    private static TextBlock Message(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static ScrollViewer PanelPage(params UIElement[] children)
    {
        var panel = new StackPanel { Spacing = 14, Padding = new(0, 0, 12, 18) };
        foreach (var child in children) panel.Children.Add(child);
        return new ScrollViewer { Content = panel };
    }

    private void BuildPages()
    {
        CanClosePreviewAsync = async () =>
        {
            if (saving || reviewing || buildingReport) return false;
            if (!checking) return true;
            if (!await ConfirmAsync("Stop online checks and close?", "This cancels remaining requests. A lookup already sent may finish.", "Stop and close")) return false;
            await StopChecksAsync();
            return true;
        };
        AutomationProperties.SetName(monitor, "Sample local traffic every second");
        AutomationProperties.SetName(reading, "Reading local Windows status");
        AutomationProperties.SetName(adapters, "This PC’s adapters");
        AutomationProperties.SetName(adapterChoice, "View traffic for adapter");
        AutomationProperties.SetName(graph, "Receive and send rates over the last two minutes");
        monitor.Toggled += async (_, _) =>
        {
            if (!monitor.IsOn)
            {
                networkTimer.Stop();
                trafficTitle.Text = snapshot == null ? "Adapter traffic" : $"Traffic at {snapshot.Time}";
                return;
            }
            networkTimer.Start();
            await GuardAsync(() => ReadNetworkAsync(true));
        };
        networkTimer.Tick += async (_, _) => await GuardAsync(() => ReadNetworkAsync(false));
        AddAccelerator(VirtualKey.F5, VirtualKeyModifiers.None, async () => await GuardAsync(() => ReadNetworkAsync(true)));
        graph.SizeChanged += (_, _) => DrawTraffic();
        ToolTipService.SetToolTip(graph, sampleTip);
        graph.PointerMoved += (_, args) =>
        {
            double age = chartSeconds * (1 - args.GetCurrentPoint(graph).Position.X / Math.Max(1, graph.ActualWidth));
            var nearest = current?.Samples.MinBy(s => Math.Abs(s.Age - age));
            static string Rate(double? value) => value is double n ? $"{8 * n:N0} bit/s" : "—";
            sampleTip.Content = nearest == null || Math.Abs(nearest.Age - age) > 2.5
                ? "No sample at this time."
                : $"{nearest.Time}   ·   ↓ {Rate(nearest.Rx)}   ↑ {Rate(nearest.Tx)}";
        };
        adapters.SelectionChanged += (_, _) => PinAdapter(adapters.SelectedIndex);
        adapterChoice.SelectionChanged += (_, _) => PinAdapter(adapterChoice.SelectedIndex);
        status.FontSize = 26;
        status.TextWrapping = TextWrapping.Wrap;
        statusLine.TextWrapping = TextWrapping.Wrap;
        statusLine.TextTrimming = TextTrimming.None;
        counters.IsTextSelectionEnabled = reveal.IsTextSelectionEnabled = true;
        reveal.Visibility = Visibility.Collapsed;
        var actions = Commands(monitor, ActionButton("Refresh", () => ReadNetworkAsync(true), true));
        var readings = new Grid { ColumnSpacing = 20 };
        readings.ColumnDefinitions.Add(new ColumnDefinition());
        readings.ColumnDefinitions.Add(new ColumnDefinition());
        readings.Children.Add(new StackPanel { Children = { Caption("↓  Receive  ·  solid"), receive } });
        var upstream = new StackPanel { Children = { Caption("↑  Send  ·  dashed"), send } };
        Grid.SetColumn(upstream, 1);
        readings.Children.Add(upstream);
        Button Navigate(string label, int page) => ActionButton(label, () => { GoTo(page); return Task.CompletedTask; });
        var overview = PanelPage(
            Card(new StackPanel { Spacing = 9, Children = {
                Caption("Connection diagnosis   ·   Whole PC, not the selected adapter"), status, statusLine, advice, reading,
                new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children =
                {
                    Navigate("View checks", 2), Navigate("Outages", 3), Navigate("Preview report", 4)
                } }
            } }),
            Card(new StackPanel
            {
                Spacing = 12, Children =
                {
                    trafficTitle, adapterChoice, readings, graph, graphScale, linkSummary,
                    Message("Traffic may include local transfers and VPNs. Link speed is not internet speed. Selection does not change routing."),
                    new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Children =
                    {
                        Navigate("Inspect adapter", 1),
                        ActionButton("Use automatic selection", UseAutomaticAsync)
                    } }
                }
            }));
        AddPage("Overview", "\uE774", overview, commands: actions);

        details.Children.Add(selectedName);
        details.Children.Add(counters);
        details.Children.Add(signalMeter);
        details.Children.Add(signalNote);
        details.Children.Add(ActionButton("Show or hide IP configuration", RevealAsync));
        details.Children.Add(reveal);
        details.Children.Add(Message("Addresses and gateways are local Windows settings, not reachability tests. Errors, discards and byte counts are cumulative since the driver’s last reset."));
        var adapterPage = PanelPage(
            Card(new StackPanel { Spacing = 8, Children = {
                lastReading, adapterEmpty, adapters, ActionButton("Use automatic selection", UseAutomaticAsync),
                Message("Automatic selection prefers a connected gateway, then hardware. It does not change routing.")
            } }),
            Card(details));
        adapterPage.IsTabStop = false;
        adapterPage.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) =>
        {
            if (adapterPage.Visibility != Visibility.Visible) HideAddresses();
        });
        AddPage("Adapters", "\uE968", adapterPage, commands: Commands(ActionButton("Refresh", () => ReadNetworkAsync(true), true)));
        BuildChecks();
        AddPage("History", "\uE81C", PanelPage(Card(new StackPanel
        {
            Spacing = 9, Children =
            {
                Heading("Observed internet loss"), historyNote,
                Message("Windows status only. A gap of over five seconds or an unknown reading ends an observation, not necessarily an outage. The last 64 periods stay in memory.")
            }
        }), periods, CheckHistory()), RefreshChecksAsync, Commands(ActionButton("Refresh", () => ReadNetworkAsync(true))));
        BuildReport();
    }

    private async Task ReadNetworkAsync(bool refresh)
    {
        if (sampling) return;
        sampling = true;
        if (refresh) reading.Visibility = Visibility.Visible;
        try
        {
            var result = (await CallAsync(new { op = "sample", refresh })).Deserialize<Snapshot>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("No Windows status was returned.");
            var old = snapshot;
            snapshot = result;
            DisplayAssessment(result.Assessment);
            localExpiry.Stop();
            localExpiry.Start();
            trafficTitle.Text = monitor.IsOn ? "Live adapter traffic" : $"Traffic at {result.Time}";
            lastReading.Text = $"{result.Connected} of {result.Adapters.Length} connected   ·   {result.Time}   ·   ↓ Receive   ↑ Send";
            adapterEmpty.Text = result.Available ? "No non-loopback adapters listed." : "Couldn’t read adapters. Refresh to retry.";
            adapterEmpty.Visibility = ShowIf(result.Adapters.Length == 0);
            if (old == null || !old.Adapters.Select(Identity).SequenceEqual(result.Adapters.Select(Identity)))
            {
                changing = true;
                try
                {
                    adapterRows = result.Adapters.Select(_ => Message("")).ToArray();
                    adapters.ItemsSource = adapterRows;
                    adapterChoice.ItemsSource = result.Adapters.Select(a => $"{a.Name}   ·   {a.Link}").ToArray();
                }
                finally { changing = false; }
            }
            for (int i = 0; i < adapterRows.Length; i++)
            {
                var row = result.Adapters[i];
                adapterRows[i].Text = $"{row.Name}   ·   {row.Medium}   ·   {row.Link}     ↓ {row.Receive ?? "—"}     ↑ {row.Send ?? "—"}";
            }
            int index = Array.FindIndex(result.Adapters, a => a.Id == pinned);
            if (index < 0)
            {
                pinned = null;
                index = Array.FindIndex(result.Adapters, a => a.Id == result.Preferred);
            }
            SelectAdapter(index);
            historyNote.Text = $"Since {result.Since}   ·   Through {result.Time}   ·   " +
                (result.Protocol == null ? "Windows status unavailable" : result.Outages.Length == 0 ? "No loss observed" : $"{result.Outages.Length} observed periods");
            if (old == null || !old.Outages.SequenceEqual(result.Outages))
            {
                periods.Children.Clear();
                foreach (var period in result.Outages)
                    periods.Children.Add(Card(new StackPanel { Spacing = 4, Children = {
                        Heading($"{period.Start}   ·   {period.Initial}"), Message($"{period.Duration}   ·   {period.End}") } }));
            }
        }
        catch
        {
            monitor.IsOn = false;
            throw;
        }
        finally { reading.Visibility = Visibility.Collapsed; sampling = false; }

        static (string, string, string, string) Identity(Adapter row) => (row.Id, row.Name, row.Medium, row.Link);
    }

    private void PinAdapter(int index)
    {
        if (changing || snapshot?.Adapters.ElementAtOrDefault(index) is not Adapter next) return;
        pinned = next.Id;
        SelectAdapter(index);
    }

    private Task UseAutomaticAsync()
    {
        pinned = null;
        if (snapshot != null) SelectAdapter(Array.FindIndex(snapshot.Adapters, a => a.Id == snapshot.Preferred));
        return Task.CompletedTask;
    }

    private void MarkStale()
    {
        if (snapshot == null) return;
        trafficTitle.Text = $"Last traffic sample at {snapshot.Time}";
        const string guidance = "   ·   Stale reading. F5 refreshes Windows data.";
        lastReading.Text += guidance;
        historyNote.Text += guidance;
    }

    private void SelectAdapter(int index)
    {
        if (changing || snapshot == null) return;
        var next = snapshot.Adapters.ElementAtOrDefault(index);
        if (current?.Id != next?.Id || current?.Link != next?.Link) HideAddresses();
        current = next;
        changing = true;
        try { adapters.SelectedIndex = adapterChoice.SelectedIndex = index; }
        finally { changing = false; }
        details.Visibility = ShowIf(next != null);
        receive.Text = next?.Receive ?? "—";
        send.Text = next?.Send ?? "—";
        chartSeconds = Math.Clamp(Math.Ceiling(next?.Samples.FirstOrDefault()?.Age ?? 0), 15, 120);
        graphScale.Text = next?.Peak is string peak
            ? $"{(pinned == null ? "Automatic" : "Selected")}   ·   Last {chartSeconds:0} s   ·   Peak {peak}   ·   Gaps break the line"
            : "Two connected samples are needed. Turn on Live or refresh again within five seconds.";
        linkSummary.Text = next == null ? "" : $"{next.Medium}   ·   {next.Link}" +
            (next.Speed == null ? "" : $"   ·   Link ↓ / ↑ {next.Speed}") + (next.Signal == null ? "" : $"   ·   {next.Signal}");
        DrawTraffic();
        if (next == null) return;
        selectedName.Text = next.Name;
        counters.Text = $"{next.Description}\n{next.Medium}   ·   {next.Link}   ·   MTU {next.Mtu}\n" +
            $"Receive / send   ·   Link speed {next.Speed ?? "—"}\nBytes   {next.Bytes}\nErrors   {next.Errors}\nDiscards   {next.Discards}" +
            $"\n\nIP configuration   ·   {next.Config ?? "Unavailable"}";
        signalMeter.Visibility = ShowIf(next.Dbm.HasValue);
        if (next.Dbm is int dbm)
        {
            signalMeter.Value = Math.Clamp(2 * (dbm + 100), 0, 100);
            AutomationProperties.SetName(signalMeter, $"Wi-Fi signal: {next.Signal}");
        }
        signalNote.Visibility = ShowIf(next.Signal != null);
        signalNote.Text = $"Wi-Fi signal   {next.Signal}" + (next.Restricted
            ? "\nWindows restricted signal access. Check desktop Location privacy or policy if appropriate; F5 retries."
            : next.Dbm.HasValue ? "\nDriver-reported RSSI: closer to zero is stronger. Signal alone does not determine speed." : "");
    }

    private void DrawTraffic()
    {
        graph.Children.Clear();
        if (current?.Peak == null || graph.ActualWidth <= 0) return;
        double peak = Math.Max(1, current.Samples.Max(s => Math.Max(s.Rx ?? 0, s.Tx ?? 0)));
        foreach (double y in new[] { 2d, 52d, 102d })
            graph.Children.Add(new Line { X1 = 0, X2 = graph.ActualWidth, Y1 = y, Y2 = y,
                Stroke = send.Foreground, Opacity = 0.2 });
        foreach (bool inbound in new[] { true, false })
        {
            Polyline? line = null;
            foreach (var sample in current.Samples)
            {
                if ((inbound ? sample.Rx : sample.Tx) is not double value) { line = null; continue; }
                if (line == null)
                {
                    line = new Polyline
                    {
                        Points = new PointCollection(),
                        Stroke = inbound ? (Brush)Application.Current.Resources["PreviewAccent"] : send.Foreground,
                        StrokeThickness = 2.2
                    };
                    if (!inbound) line.StrokeDashArray = new DoubleCollection { 3, 2 };
                    graph.Children.Add(line);
                }
                var point = new Point((1 - sample.Age / chartSeconds) * graph.ActualWidth, 102 - 100 * value / peak);
                if (line.Points.Count == 0)
                {
                    var dot = new Ellipse { Width = 5, Height = 5, Fill = line.Stroke };
                    Canvas.SetLeft(dot, point.X - 2.5);
                    Canvas.SetTop(dot, point.Y - 2.5);
                    graph.Children.Add(dot);
                }
                line.Points.Add(point);
            }
        }
    }

    private void HideAddresses()
    {
        revealVersion++;
        reveal.Text = "";
        reveal.Visibility = Visibility.Collapsed;
    }

    private async Task RevealAsync()
    {
        if (reveal.Visibility == Visibility.Visible) { HideAddresses(); return; }
        if (current?.Config == null) { Notify("Windows did not provide this adapter’s IP configuration."); return; }
        int version = ++revealVersion;
        var ip = await CallAsync(new { op = "addresses", id = current.Id });
        if (version != revealVersion) return;
        string Values(string key) => ip.GetProperty(key).GetArrayLength() > 0
            ? string.Join(", ", ip.GetProperty(key).EnumerateArray().Select(v => v.GetString())) : "None listed";
        reveal.Text = $"Snapshot at {snapshot?.Time}   ·   Configured addresses only\nLocal   {Values("local")}\nGateways   {Values("gateways")}\nDNS   {Values("dns")}";
        reveal.Visibility = Visibility.Visible;
    }

    partial void OnPreviewClosed()
    {
        networkTimer.Stop();
        localExpiry.Stop();
        checkTimer.Stop();
        evidenceExpiry.Stop();
    }
}
