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
    private readonly FontIcon diagnosisIcon = new() { Glyph = "\uE774", FontSize = 18 };
    private readonly TextBlock status = Heading("Check this PC’s connection");
    private readonly TextBlock statusLine = Note("Windows counters show local traffic and connection status.");
    private readonly TextBlock evidence = Message("Online checks are optional. You’ll review the requests before contacting Microsoft.");
    private readonly TextBlock advice = Message("Refresh (F5) for a local reading or turn on Live to sample every second.");
    private readonly ProgressBar reading = new() { Visibility = Visibility.Collapsed, IsIndeterminate = true };
    private readonly TextBlock lastReading = Note("Not sampled yet");
    private readonly ComboBox adapterChoice = new()
    {
        HorizontalAlignment = HorizontalAlignment.Stretch, PlaceholderText = "No adapter selected", IsEnabled = false
    };
    private readonly ListView adapters = new() { MaxHeight = 420, SelectionMode = ListViewSelectionMode.Single };
    private readonly Border adapterEmpty = new();
    private readonly Border inspectorHint = EmptyInset("\uE9D5", "Adapter details",
        "Select an adapter to inspect its link, counters and IP configuration.");
    private readonly TextBlock selectedName = Heading("");
    private readonly TextBlock counters = Message("");
    private readonly TextBlock configuration = Message("");
    private readonly RateCells speed = new(), bytes = new(), errors = new(), discards = new();
    private readonly TextBlock signalNote = Message("");
    private readonly ProgressBar signalMeter = new() { Maximum = 100 };
    private readonly TextBlock reveal = Message("");
    private Button? revealAction;
    private readonly StackPanel details = new() { Spacing = 10, Visibility = Visibility.Collapsed };
    private readonly TextBlock receive = Figure(), send = Figure();
    private readonly TextBlock graphScale = Note("");
    private readonly TextBlock linkSummary = Message("");
    private readonly TextBlock trafficTitle = Heading("Adapter traffic");
    private readonly Canvas graph = new() { Height = 168, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
    private readonly Border trafficPlot = new();
    private readonly Border waitingForTraffic = EmptyInset("\uE9D9", "Waiting for traffic",
        "Turn on Live or refresh twice within five seconds on a connected adapter.");
    private readonly ToolTip sampleTip = new();
    private readonly StackPanel periods = new() { Spacing = 6 };
    private TextBlock? latestDuration;
    private readonly TextBlock historyNote = Note("Turn on Live on Overview to record changes while this window is open.");
    private RateCells[] adapterRows = [];
    private double chartSeconds = 120;
    private Snapshot? snapshot;
    private Adapter? current;
    private string? pinned;
    private bool changing, sampling, saving;
    private int revealVersion;

    private static TextBlock Message(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };

    private static Border EmptyInset(string glyph, string title, string message)
    {
        var hint = RustyUi.Empty(glyph, title, message);
        hint.Style = StyleFor("Inset");
        return hint;
    }

    private static TextBlock Note(string text)
    {
        var note = Caption(text);
        note.TextWrapping = TextWrapping.Wrap;
        note.TextTrimming = TextTrimming.None;
        return note;
    }

    private static TextBlock Figure()
    {
        var value = RustyUi.Cell("—", numeric: true);
        value.FontSize = 18;
        value.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
        return value;
    }

    private static StackPanel Group(params UIElement[] children)
    {
        var panel = new StackPanel { Spacing = 8 };
        foreach (var child in children) panel.Children.Add(child);
        return panel;
    }

    private static Grid RateRow(FrameworkElement label, FrameworkElement rx, FrameworkElement tx) =>
        RustyUi.Cells((label, 1.45), (rx, 1), (tx, 1));

    private static Grid RateHeading(string title) => RateRow(RustyUi.Cell(title, muted: true),
        RustyUi.Cell("Receive", true, true), RustyUi.Cell("Send", true, true));

    private sealed class RateCells
    {
        public TextBlock Rx { get; } = RustyUi.Cell("", numeric: true);
        public TextBlock Tx { get; } = RustyUi.Cell("", numeric: true);

        public Grid Counter(string name)
        {
            Rx.IsTextSelectionEnabled = Tx.IsTextSelectionEnabled = true;
            Rx.TextWrapping = Tx.TextWrapping = TextWrapping.Wrap;
            Rx.TextTrimming = Tx.TextTrimming = TextTrimming.None;
            return RateRow(Message(name), Rx, Tx);
        }

        public void Update(string? pair)
        {
            var values = pair?.Split(" / ", 2, StringSplitOptions.TrimEntries);
            Rx.Text = values?[0] ?? "—";
            Tx.Text = values?.ElementAtOrDefault(1) ?? "—";
        }
    }

    private static ScrollViewer PanelPage(params UIElement[] children)
    {
        var panel = Group(children);
        panel.Spacing = 12;
        panel.Padding = new(0, 0, 8, 12);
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
        Root.ActualThemeChanged += (_, _) => { DrawTraffic(); DrawChecks(); };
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
        status.TextWrapping = selectedName.TextWrapping = trafficTitle.TextWrapping = TextWrapping.Wrap;
        status.TextTrimming = selectedName.TextTrimming = trafficTitle.TextTrimming = TextTrimming.None;
        counters.IsTextSelectionEnabled = configuration.IsTextSelectionEnabled = reveal.IsTextSelectionEnabled = true;
        reveal.Visibility = Visibility.Collapsed;
        var actions = Commands(monitor, ActionButton("Refresh", () => ReadNetworkAsync(true), true));
        var readings = RustyUi.Cells(
            (Group(Note("↓  Receive · solid"), receive), 1),
            (Group(Note("↑  Send · dashed"), send), 1));
        trafficPlot.Child = waitingForTraffic;
        graphScale.Visibility = linkSummary.Visibility = Visibility.Collapsed;
        Button Navigate(string label, int page) => ActionButton(label, () => { GoTo(page); return Task.CompletedTask; });
        var diagnosis = Card(Group(
            Row(RustyUi.Inset(diagnosisIcon), Group(Note("Whole PC"), status), new Grid()),
            reading, statusLine, evidence, RustyUi.Inset(Group(Caption("Next step"), advice)),
            RustyUi.Toolbar(Navigate("View checks", 2), Navigate("Outages", 3), Navigate("Preview report", 4))));
        diagnosis.VerticalAlignment = VerticalAlignment.Top;
        var traffic = Card(Group(trafficTitle, adapterChoice, readings, trafficPlot, graphScale, linkSummary,
            RustyUi.Toolbar(Navigate("Inspect adapter", 1), ActionButton("Use automatic selection", UseAutomaticAsync)),
            Note("Traffic includes local transfers and VPNs. Link speed isn’t internet speed. Selection doesn’t change routing.")));
        AddPage("Overview", "\uE774", PanelPage(RustyUi.Pair(diagnosis, traffic, 790, .72)), commands: actions);

        adapters.ItemContainerStyle = StyleFor("ResultItem");
        var adapterHeader = RateHeading("Adapter");
        adapterHeader.Margin = new(12, 0, 14, 5);
        adapters.Header = adapterHeader;
        adapters.Visibility = Visibility.Collapsed;
        adapterEmpty.Child = EmptyInset("\uE968", "No reading yet", "Refresh to list this PC’s network adapters.");
        details.Children.Add(selectedName);
        details.Children.Add(counters);
        details.Children.Add(RustyUi.Inset(Group(RateHeading("Counter"), speed.Counter("Link speed"),
            bytes.Counter("Bytes"), errors.Counter("Errors"), discards.Counter("Discards"))));
        details.Children.Add(Note("Counts are cumulative since the driver’s last reset."));
        details.Children.Add(signalMeter);
        details.Children.Add(signalNote);
        details.Children.Add(configuration);
        revealAction = ActionButton("Show IP configuration", RevealAsync);
        details.Children.Add(revealAction);
        details.Children.Add(reveal);
        details.Children.Add(Note("Configured addresses and gateways are local settings, not reachability tests."));
        var inventory = Card(Group(lastReading, adapterEmpty, adapters, ActionButton("Use automatic selection", UseAutomaticAsync),
            Note("Automatic selection prefers a connected gateway, then hardware. It doesn’t change routing.")));
        var adapterPage = PanelPage(RustyUi.Pair(inventory, Card(Group(inspectorHint, details)), 820, 1.12));
        adapterPage.IsTabStop = false;
        adapterPage.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) =>
        {
            if (adapterPage.Visibility != Visibility.Visible) HideAddresses();
        });
        AddPage("Adapters", "\uE968", adapterPage, commands: Commands(ActionButton("Refresh", () => ReadNetworkAsync(true), true)));
        BuildChecks();
        var observations = Card(Group(Heading("Observed internet loss"), historyNote,
            new ScrollViewer { Content = periods, MaxHeight = 220 },
            Note("Windows status only · Last 64 periods in memory. A gap over five seconds or an unknown reading ends the observation, not necessarily the outage.")));
        AddPage("History", "\uE81C", PanelPage(observations, CheckHistory()), RefreshChecksAsync,
            Commands(ActionButton("Refresh", () => ReadNetworkAsync(true))));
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
            lastReading.Text = $"{result.Connected} of {result.Adapters.Length} connected   ·   {result.Time}";
            if (result.Adapters.Length == 0 && (old?.Available != result.Available || old?.Adapters.Length != 0))
                adapterEmpty.Child = result.Available
                    ? EmptyInset("\uE968", "No adapters listed", "Windows did not return any non-loopback adapters.")
                    : EmptyInset("\uE7BA", "Adapters unavailable", "Refresh to retry the Windows reading.");
            adapterChoice.IsEnabled = result.Adapters.Length > 0;
            adapters.Visibility = ShowIf(adapterChoice.IsEnabled);
            adapterEmpty.Visibility = ShowIf(!adapterChoice.IsEnabled);
            if (old == null || !old.Adapters.Select(Identity).SequenceEqual(result.Adapters.Select(Identity)))
            {
                changing = true;
                try
                {
                    adapterRows = result.Adapters.Select(_ => new RateCells()).ToArray();
                    adapters.ItemsSource = result.Adapters.Select((a, i) =>
                    {
                        var name = Group(RustyUi.Cell(a.Name), Note($"{a.Medium} · {a.Link}"));
                        name.Spacing = 2;
                        ToolTipService.SetToolTip(name, a.Name);
                        return RateRow(name, adapterRows[i].Rx, adapterRows[i].Tx);
                    }).ToArray();
                    adapterChoice.ItemsSource = result.Adapters.Select(a => $"{a.Name}   ·   {a.Link}").ToArray();
                }
                finally { changing = false; }
            }
            for (int i = 0; i < adapterRows.Length; i++)
            {
                var row = result.Adapters[i];
                adapterRows[i].Rx.Text = row.Receive ?? "—";
                adapterRows[i].Tx.Text = row.Send ?? "—";
                AutomationProperties.SetName((Grid)adapters.Items[i],
                    $"{row.Name}, {row.Medium}, {row.Link}, receive {adapterRows[i].Rx.Text}, send {adapterRows[i].Tx.Text}");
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
            if (old == null || !old.Outages.SequenceEqual(result.Outages)) DisplayPeriods(old?.Outages, result.Outages);
        }
        catch
        {
            monitor.IsOn = false;
            throw;
        }
        finally { reading.Visibility = Visibility.Collapsed; sampling = false; }

        static (string, string, string, string) Identity(Adapter row) => (row.Id, row.Name, row.Medium, row.Link);
    }

    private void DisplayPeriods(Period[]? previous, Period[] rows)
    {
        if (latestDuration != null && previous is { Length: > 0 } && previous.Length == rows.Length &&
            previous[0] with { Duration = rows[0].Duration } == rows[0] && previous.Skip(1).SequenceEqual(rows.Skip(1)))
        {
            latestDuration.Text = rows[0].Duration;
            return;
        }
        periods.Children.Clear();
        latestDuration = null;
        if (rows.Length == 0) return;
        Grid Line(string start, string initial, string end, TextBlock duration, bool heading = false) =>
            RustyUi.Cells((Note(start), 1.25), (heading ? Note(initial) : Message(initial), 1),
                (heading ? Note(end) : Message(end), 1.25), (duration, .72));
        periods.Children.Add(Line("Started", "Initial state", "Last status", RustyUi.Cell("Duration", true, true), true));
        foreach (var period in rows)
        {
            var duration = RustyUi.Cell(period.Duration, numeric: true);
            latestDuration ??= duration;
            periods.Children.Add(Line(period.Start, period.Initial, period.End, duration));
        }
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
        inspectorHint.Visibility = ShowIf(next == null);
        receive.Text = next?.Receive ?? "—";
        send.Text = next?.Send ?? "—";
        chartSeconds = Math.Clamp(Math.Ceiling(next?.Samples.FirstOrDefault()?.Age ?? 0), 15, 120);
        var plot = next?.Peak == null ? (UIElement)waitingForTraffic : graph;
        if (trafficPlot.Child != plot) trafficPlot.Child = plot;
        graphScale.Visibility = ShowIf(next?.Peak != null);
        graphScale.Text = $"Last {chartSeconds:0} s   ·   Peak {next?.Peak}   ·   Gaps break the line";
        linkSummary.Visibility = ShowIf(next != null);
        linkSummary.Text = next == null ? "" : $"{(pinned == null ? "Automatic" : "Selected")}   ·   {next.Medium}   ·   {next.Link}" +
            (next.Speed == null ? "" : $"   ·   Link ↓ / ↑ {next.Speed}") + (next.Signal == null ? "" : $"   ·   {next.Signal}");
        DrawTraffic();
        if (next == null) return;
        selectedName.Text = next.Name;
        counters.Text = $"{next.Description}\n{next.Medium}   ·   {next.Link}   ·   MTU {next.Mtu}";
        speed.Update(next.Speed);
        bytes.Update(next.Bytes);
        errors.Update(next.Errors);
        discards.Update(next.Discards);
        configuration.Text = next.Config ?? "IP configuration unavailable";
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
        double bottom = graph.Height - 3;
        foreach (double y in new[] { 3d, graph.Height / 2, bottom })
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
                var point = new Point((1 - sample.Age / chartSeconds) * graph.ActualWidth, bottom - (bottom - 3) * value / peak);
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
        if (revealAction != null) revealAction.Content = "Show IP configuration";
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
        if (revealAction != null) revealAction.Content = "Hide IP configuration";
    }

    partial void OnPreviewClosed()
    {
        networkTimer.Stop();
        localExpiry.Stop();
        checkTimer.Stop();
        evidenceExpiry.Stop();
    }
}
