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
    private sealed record Assessment(string Title, string Tone, string Windows, string Evidence, string Next, string[] Notes);
    private sealed record Review(ulong ReviewId, int Rounds, int Budget, string Http, string Https);
    private sealed record Phase(string Name, string Outcome, string? Time, bool? Success);
    private sealed record Trial(string Time, string Title, string Detail, Phase[] Phases, double? Ms);
    private sealed record CheckState(bool Running, bool Stopping, string? Notice, string? Progress, string? Stats,
        Trial[] Trials, Trial[] History, Assessment Assessment, int? ExpiresInMs);

    private readonly DispatcherTimer checkTimer = new() { Interval = TimeSpan.FromMilliseconds(300) };
    private readonly DispatcherTimer localExpiry = new() { Interval = TimeSpan.FromSeconds(5.2) };
    private readonly DispatcherTimer evidenceExpiry = new();
    private readonly List<Button> stops = [];
    private readonly ComboBox rounds = new() { ItemsSource = new[] { "Once", "3 rounds", "5 rounds" }, SelectedIndex = 0, MinWidth = 125 };
    private readonly TextBlock checkProgress = Heading("No checks yet");
    private readonly TextBlock totals = Message("");
    private readonly StackPanel trend = new() { Spacing = 6 };
    private readonly StackPanel currentTrial = new() { Spacing = 8 };
    private readonly ListView priorChecks = new() { MaxHeight = 252 };
    private readonly Canvas checkGraph = new() { Height = 108, Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent) };
    private readonly TextBlock checkScale = Note("");
    private readonly Border noChecks = EmptyInset("\uE81C", "No rounds recorded",
        "Completed or cancelled rounds from Online checks appear here for this session.");
    private readonly StackPanel inspection = new() { Spacing = 8 };
    private readonly Border startControls = new();
    private readonly Border checkResults = new();
    private Trial[] history = [];
    private bool reviewing, checking, readingChecks;

    private Panel Commands(params UIElement[] items)
    {
        var stop = ActionButton("Stop checks", StopChecksAsync);
        stops.Add(stop);
        stop.Visibility = Visibility.Collapsed;
        return RustyUi.Toolbar([stop, .. items]);
    }

    private void BuildChecks()
    {
        AutomationProperties.SetName(rounds, "Number of online check rounds");
        checkProgress.TextWrapping = TextWrapping.Wrap;
        startControls.Child = RustyUi.Toolbar(rounds, ActionButton("Review requests…", ReviewChecksAsync, true));
        checkTimer.Tick += async (_, _) => await GuardAsync(RefreshChecksAsync);
        localExpiry.Tick += async (_, _) => { localExpiry.Stop(); MarkStale(); await GuardAsync(RefreshEvidenceAsync); };
        evidenceExpiry.Tick += async (_, _) => { evidenceExpiry.Stop(); await GuardAsync(RefreshEvidenceAsync); };
        AddAccelerator(VirtualKey.R, VirtualKeyModifiers.Control, async () => await GuardAsync(ReviewChecksAsync));
        AddAccelerator(VirtualKey.Escape, VirtualKeyModifiers.None, async () =>
        {
            if (checking) await GuardAsync(StopChecksAsync);
        });
        static Grid Request(string method, string destination) =>
            RustyUi.Cells((RustyUi.Cell(method, muted: true), .8), (Message(destination), 3.5));
        var review = Card(Group(Heading("Microsoft connectivity check"),
            Message("Optional · Uses the PC’s current route, not the adapter selected on Overview. Nothing connects until you approve."),
            RustyUi.Inset(Group(Request("DNS", "Windows lookup for www.msftconnecttest.com"),
                Request("GET", "http://www.msftconnecttest.com/connecttest.txt"),
                Request("HEAD", "https://www.microsoft.com/"))),
            startControls, Note("Ctrl+R to review · Esc to stop · 5 seconds per phase · 2 seconds between rounds"),
            Note("HTTP requires status 200 and exact text with no redirects. HTTPS checks the certificate and headers even if the first lookup fails. No cookies, sign-in or custom destinations.")));
        review.VerticalAlignment = VerticalAlignment.Top;
        var results = Group(Card(Group(checkProgress, totals, currentTrial)),
            Card(Group(Heading("HTTPS response by round"), trend,
                Note("Median uses completed connections. Jitter compares adjacent successful rounds; failure breaks the sequence. Times measure requests, not ping."))));
        AddPage("Online checks", "\uE774", PanelPage(RustyUi.Pair(review, results, 780, .87)),
            RefreshChecksAsync, Commands());
    }

    private Border CheckHistory()
    {
        AutomationProperties.SetName(priorChecks, "Last 60 rounds, most recent first");
        priorChecks.ItemContainerStyle = StyleFor("ResultItem");
        var header = HistoryRow("Time", "Result", "HTTPS", true);
        header.Margin = new(12, 0, 14, 5);
        priorChecks.Header = header;
        priorChecks.SelectionChanged += (_, _) => Inspect(inspection, history.ElementAtOrDefault(priorChecks.SelectedIndex));
        AutomationProperties.SetName(checkGraph, "HTTPS response times in attempt order, oldest to newest");
        checkGraph.SizeChanged += (_, _) => DrawChecks();
        var tip = new ToolTip();
        ToolTipService.SetToolTip(checkGraph, tip);
        int Nearest(double x)
        {
            double fraction = (x - 6) / Math.Max(1, checkGraph.ActualWidth - 12);
            return (int)Math.Round(Math.Clamp(1 - fraction, 0, 1) * (history.Length - 1));
        }
        checkGraph.PointerMoved += (_, args) =>
        {
            var row = history.ElementAtOrDefault(Nearest(args.GetCurrentPoint(checkGraph).Position.X));
            if (row != null) tip.Content = $"{row.Time}   ·   {row.Phases[2].Outcome}   ·   {row.Phases[2].Time ?? "—"}";
        };
        checkGraph.Tapped += (_, args) =>
        {
            if (history.Length == 0) return;
            priorChecks.SelectedIndex = Nearest(args.GetPosition(checkGraph).X);
            priorChecks.ScrollIntoView(priorChecks.SelectedItem);
        };
        checkResults.Child = Group(checkGraph, checkScale,
            RustyUi.Pair(priorChecks, RustyUi.Inset(inspection), 765, 1.1));
        checkResults.Visibility = Visibility.Collapsed;
        return Card(Group(Heading("Online checks · last 60 rounds"), noChecks, checkResults));
    }

    private static Grid HistoryRow(string time, string result, string duration, bool header = false) =>
        RustyUi.Cells((RustyUi.Cell(time, muted: true), 1.5), (RustyUi.Cell(result, muted: header), 1.7),
            (RustyUi.Cell(duration, true, header), .85));

    private void DrawChecks()
    {
        checkGraph.Children.Clear();
        checkScale.Visibility = checkGraph.Visibility = ShowIf(history.Length != 0);
        if (history.Length == 0 || checkGraph.ActualWidth <= 12) return;
        double peak = Math.Max(1, history.Max(row => row.Ms ?? 0));
        checkScale.Text = $"HTTPS 0–{peak:0.##} ms   ·   Oldest to newest, by round. × means no secure reply. Select a point for details.";
        var brush = (Brush)Application.Current.Resources["PreviewAccent"];
        Point? last = null;
        for (int i = 0; i < history.Length; i++)
        {
            double x = history.Length == 1 ? checkGraph.ActualWidth / 2 :
                6 + (checkGraph.ActualWidth - 12) * (1 - i / (history.Length - 1d));
            if (history[i].Ms is not double ms)
            {
                last = null;
                checkGraph.Children.Add(new Line { X1 = x - 3, X2 = x + 3, Y1 = 97, Y2 = 103, Stroke = checkScale.Foreground, StrokeThickness = 2 });
                checkGraph.Children.Add(new Line { X1 = x - 3, X2 = x + 3, Y1 = 103, Y2 = 97, Stroke = checkScale.Foreground, StrokeThickness = 2 });
                continue;
            }
            double y = 100 - 94 * ms / peak;
            if (last is Point previous)
                checkGraph.Children.Add(new Line { X1 = previous.X, Y1 = previous.Y, X2 = x, Y2 = y, Stroke = brush, StrokeThickness = 2 });
            var dot = new Ellipse { Width = 6, Height = 6, Fill = brush };
            Canvas.SetLeft(dot, x - 3);
            Canvas.SetTop(dot, y - 3);
            checkGraph.Children.Add(dot);
            last = new Point(x, y);
        }
    }

    private async Task ReviewChecksAsync()
    {
        if (checking || reviewing) return;
        reviewing = true;
        rounds.IsEnabled = false;
        try
        {
            GoTo(2);
            int count = rounds.SelectedIndex switch { 1 => 3, 2 => 5, _ => 1 };
            var review = (await CallAsync(new { op = "review_checks", rounds = count })).Deserialize<Review>(JsonSerializerOptions.Web)
                ?? throw new InvalidDataException("Could not review the fixed requests.");
            string detail = $"{review.Rounds} round(s) · up to {review.Budget} seconds\n\n" +
                $"Windows DNS lookup for the HTTP host\nGET {review.Http}\nHEAD {review.Https}\n\n" +
                "Your resolver sees the names. Microsoft sees your public IP. Plain HTTP is visible on the network. These direct requests use no app proxy. No report or adapter data is sent.";
            if (!await ConfirmAsync("Contact Microsoft for this batch?", detail, "Run online checks"))
            {
                await StopChecksAsync();
                return;
            }
            DisplayChecks(await CallAsync(new { op = "run_checks", review = review.ReviewId, confirmed = true }));
        }
        finally { reviewing = false; rounds.IsEnabled = true; }
    }

    private async Task StopChecksAsync() => DisplayChecks(await CallAsync(new { op = "stop_checks" }));

    private async Task RefreshChecksAsync()
    {
        if (readingChecks || reviewing) return;
        readingChecks = true;
        try { DisplayChecks(await CallAsync(new { op = "check_status" })); }
        catch
        {
            checkTimer.Stop();
            checkProgress.Text = "Status unavailable. Use Stop checks or reopen this page.";
            throw;
        }
        finally { readingChecks = false; }
    }

    private async Task RefreshEvidenceAsync()
    {
        var result = (await CallAsync(new { op = "assessment" })).Deserialize<Assessment>(JsonSerializerOptions.Web);
        if (result != null) DisplayAssessment(result);
    }

    private void DisplayAssessment(Assessment result)
    {
        status.Text = result.Title;
        diagnosisIcon.Glyph = result.Tone switch
        {
            "positive" => "\uE73E", "caution" => "\uE7BA", "offline" => "\uEB5E", _ => "\uE774"
        };
        statusLine.Text = (snapshot == null ? "" : $"{snapshot.Time}   ·   ") + result.Windows;
        evidence.Text = result.Evidence;
        advice.Text = result.Next +
            (result.Notes.Length > 0 ? "\n" + string.Join("\n", result.Notes) : "");
        AutomationProperties.SetName(status, $"Connection diagnosis · {result.Tone}: {result.Title}");
    }

    private void DisplayChecks(JsonElement reply)
    {
        var state = reply.Deserialize<CheckState>(JsonSerializerOptions.Web)
            ?? throw new InvalidDataException("Check results unavailable.");
        checking = state.Running;
        foreach (var button in stops)
        {
            button.Visibility = ShowIf(checking);
            button.Content = state.Stopping ? "Stopping…" : "Stop checks";
        }
        startControls.Visibility = ShowIf(!checking);
        if (checking) checkTimer.Start();
        else checkTimer.Stop();
        evidenceExpiry.Stop();
        if (state.ExpiresInMs is int remaining)
        {
            evidenceExpiry.Interval = TimeSpan.FromMilliseconds(remaining);
            evidenceExpiry.Start();
        }
        DisplayAssessment(state.Assessment);
        checkProgress.Text = state.Progress ?? (checking ? "Starting approved batch…" : "No checks yet");
        totals.Text = state.Stats ?? "";
        totals.Visibility = ShowIf(state.Stats != null);
        if (state.Notice != null) Notify(state.Notice);
        Inspect(currentTrial, state.Trials.LastOrDefault());
        trend.Children.Clear();
        if (state.Trials.Length == 0)
            trend.Children.Add(EmptyInset("\uE9D9", "Start a batch", "Choose the number of rounds, then review the requests."));
        double max = Math.Max(1, state.Trials.MaxBy(row => row.Ms)?.Ms ?? 1);
        for (int i = 0; i < state.Trials.Length; i++)
        {
            var trial = state.Trials[i];
            var bar = new ProgressBar { Maximum = max, Value = trial.Ms ?? 0, VerticalAlignment = VerticalAlignment.Center };
            string value = trial.Ms is double ms ? $"{ms:0.##} ms" : trial.Title;
            AutomationProperties.SetName(bar, $"Round {i + 1}: {value}");
            var time = RustyUi.Cell(value, numeric: true);
            time.TextWrapping = TextWrapping.Wrap;
            time.TextTrimming = TextTrimming.None;
            trend.Children.Add(RustyUi.Cells((Note($"Round {i + 1}"), .9), (bar, 2.2), (time, 1.35)));
            var timings = Note(string.Join("   ·   ", trial.Phases.Select(p => $"{p.Name} {p.Time ?? p.Outcome}")));
            ToolTipService.SetToolTip(timings, string.Join("\n", trial.Phases.Select(p => $"{p.Name}: {p.Outcome}")));
            trend.Children.Add(timings);
        }
        if (history.Length == state.History.Length && history.Zip(state.History).All(pair =>
            pair.First.Time == pair.Second.Time && pair.First.Title == pair.Second.Title &&
            pair.First.Phases.SequenceEqual(pair.Second.Phases))) return;
        var selected = history.ElementAtOrDefault(priorChecks.SelectedIndex);
        history = state.History;
        noChecks.Visibility = ShowIf(history.Length == 0);
        checkResults.Visibility = ShowIf(history.Length > 0);
        priorChecks.ItemsSource = history.Select(t =>
        {
            string elapsed = t.Phases[2].Time ?? "—";
            var row = HistoryRow(t.Time, t.Title, elapsed);
            string description = $"{t.Time} · {t.Title} · HTTPS {elapsed}";
            AutomationProperties.SetName(row, description);
            ToolTipService.SetToolTip(row, description);
            return row;
        }).ToArray();
        int match = selected == null ? -1 : Array.FindIndex(history, t => t.Time == selected.Time && t.Title == selected.Title);
        priorChecks.SelectedIndex = history.Length == 0 ? -1 : Math.Max(0, match);
        DrawChecks();
    }

    private static void Inspect(StackPanel panel, Trial? trial)
    {
        panel.Children.Clear();
        if (trial == null) return;
        panel.Children.Add(Note(trial.Time));
        panel.Children.Add(Message(trial.Title));
        panel.Children.Add(Message(trial.Detail));
        panel.Children.Add(RustyUi.Cells((Caption("Phase"), .9), (Caption("Result"), 2.2), (RustyUi.Cell("Time", true, true), 1)));
        foreach (var phase in trial.Phases)
            panel.Children.Add(RustyUi.Cells((Message(phase.Name), .9), (Message(phase.Outcome), 2.2),
                (RustyUi.Cell(phase.Time ?? "—", true), 1)));
    }
}
