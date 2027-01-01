using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Windows.ApplicationModel.DataTransfer;
using Windows.System;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private sealed record FrozenReport(ulong Id, bool Detailed, string Text);

    private readonly CheckBox includeAddresses = new() { Content = Message("Include private names and IP configuration") };
    private readonly TextBlock report = Message("Choose Update preview for a fresh Windows reading. It runs no online checks.");
    private readonly TextBlock reportMode = Note("No snapshot");
    private readonly TextBox reportName = new() { Header = "New .txt file name", MaxLength = 180 };
    private readonly StackPanel reportActions = new() { Spacing = 8, Visibility = Visibility.Collapsed };
    private FrozenReport? frozen;
    private bool buildingReport;
    private int reportVersion;

    private void BuildReport()
    {
        report.FontFamily = new FontFamily("Consolas");
        report.FontSize = 13;
        report.IsTextSelectionEnabled = true;
        reportActions.Children.Add(reportName);
        var copy = ActionButton("Copy report", CopyReportAsync);
        var save = ActionButton("Save in folder…", SaveReportAsync);
        ToolTipService.SetToolTip(copy, "Copy report (Ctrl+Shift+C)");
        ToolTipService.SetToolTip(save, "Save in folder (Ctrl+S)");
        reportActions.Children.Add(RustyUi.Toolbar(copy, save));
        reportActions.Children.Add(Note("Save to a local folder with an unused file name. Existing files aren’t overwritten."));
        var options = Card(Group(Heading("Sharing options"), includeAddresses,
            Note("Redacted by default. Review before copying or saving to a synced folder. Leaving Report hides private details."),
            reportActions));
        options.VerticalAlignment = VerticalAlignment.Top;
        var preview = Card(Group(Heading("Frozen preview"), reportMode, RustyUi.Inset(report)));
        var page = PanelPage(RustyUi.Pair(options, preview, 785, .62));
        includeAddresses.Checked += async (_, _) => await GuardAsync(InvalidateReportAsync);
        includeAddresses.Unchecked += async (_, _) => await GuardAsync(InvalidateReportAsync);
        page.RegisterPropertyChangedCallback(UIElement.VisibilityProperty, (_, _) =>
        {
            if (page.Visibility != Visibility.Visible) includeAddresses.IsChecked = false;
        });
        AddAccelerator(VirtualKey.C, VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift,
            async () => { if (page.Visibility == Visibility.Visible) await GuardAsync(CopyReportAsync); });
        AddAccelerator(VirtualKey.S, VirtualKeyModifiers.Control,
            async () => { if (page.Visibility == Visibility.Visible) await GuardAsync(SaveReportAsync); });
        AddPage("Report", "\uE8A5", page,
            () => frozen == null ? UpdateReportAsync(false) : Task.CompletedTask,
            Commands(ActionButton("Update preview", () => UpdateReportAsync(true), true)));
    }

    private async Task InvalidateReportAsync()
    {
        reportVersion++;
        var old = frozen;
        frozen = null;
        reportMode.Text = "No snapshot";
        report.Text = "Choose Update preview to create a new snapshot.";
        reportActions.Visibility = Visibility.Collapsed;
        if (old != null) await CallAsync(new { op = "dismiss_report", id = old.Id });
    }

    private async Task UpdateReportAsync(bool refresh)
    {
        if (buildingReport || saving) return;
        bool detailed = includeAddresses.IsChecked == true;
        int ticket = ++reportVersion;
        buildingReport = true;
        try
        {
            if (detailed && !await ConfirmAsync("Show private network details?",
                "This preview will show adapter names, hardware descriptions, local addresses, gateways and DNS servers.", "Show details")) return;
            if (refresh) await ReadNetworkAsync(true);
            if (ticket != reportVersion) return;
            var next = (await CallAsync(new { op = "report", detailed, confirmed = detailed }))
                .Deserialize<FrozenReport>(JsonSerializerOptions.Web) ?? throw new IOException("Report unavailable.");
            if (ticket != reportVersion)
            {
                await CallAsync(new { op = "dismiss_report", id = next.Id });
                return;
            }
            frozen = next;
            reportMode.Text = (next.Detailed ? "Includes private details" : "Redacted") +
                " · Live readings won’t change this snapshot.";
            report.IsTextSelectionEnabled = !next.Detailed;
            report.Text = next.Text;
            if (string.IsNullOrWhiteSpace(reportName.Text)) reportName.Text = $"Rusty Network {DateTime.Now:yyyyMMdd-HHmmss}.txt";
            reportActions.Visibility = Visibility.Visible;
        }
        finally { buildingReport = false; }
    }

    private async Task<bool> ApproveReportAsync(FrozenReport reviewed, string action) =>
        (!reviewed.Detailed || await ConfirmAsync($"{action} private network details?",
            "This report includes network addresses, gateways, DNS servers and adapter names. Other apps or synced folders can retain a copy.",
            $"{action} details")) && frozen == reviewed;

    private async Task CopyReportAsync()
    {
        if (buildingReport || frozen is not { } reviewed || !await ApproveReportAsync(reviewed, "Copy")) return;
        var data = new DataPackage();
        data.SetText(reviewed.Text);
        if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions { IsAllowedInHistory = false, IsRoamable = false }))
            throw new IOException("Windows could not copy the report. Try again.");
        Notify("Copied this preview without clipboard history or roaming.", InfoBarSeverity.Success);
    }

    private async Task SaveReportAsync()
    {
        if (saving || buildingReport || frozen is not { } reviewed) return;
        saving = true;
        try
        {
            if (!await ApproveReportAsync(reviewed, "Save") || await OpenFolderAsync() is not string folder || frozen != reviewed) return;
            var path = await CallAsync(new { op = "save", id = reviewed.Id, folder, name = reportName.Text, confirmed = reviewed.Detailed });
            reportName.Text = "";
            reportName.PlaceholderText = "Enter a new name before saving another copy";
            Notify($"Saved {path.GetString()}", InfoBarSeverity.Success);
        }
        finally { saving = false; }
    }
}
