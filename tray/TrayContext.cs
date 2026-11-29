using System.Diagnostics;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using Microsoft.Win32;

namespace PulseTray;

/// <summary>
/// Lives in the notification area, polls the Pulse server and shows a
/// coloured dot: green = all up, red = something is down, grey = no connection.
/// </summary>
internal sealed class TrayContext : ApplicationContext
{
    private const string AutostartKey = @"Software\Microsoft\Windows\CurrentVersion\Run";
    private const string AutostartName = "PulseTray";
    private static readonly TimeSpan PollInterval = TimeSpan.FromSeconds(15);

    private readonly Uri _baseUri;
    private readonly HttpClient _http = new() { Timeout = TimeSpan.FromSeconds(8) };
    private readonly NotifyIcon _tray;
    private readonly ToolStripMenuItem _statusItem;
    private readonly ToolStripMenuItem _autostartItem;
    private readonly System.Windows.Forms.Timer _timer;
    private readonly Dictionary<TrayState, Icon> _icons;

    private TrayState _state = TrayState.Unknown;
    private int _lastDown;
    private bool _polling;

    public TrayContext(Uri baseUri)
    {
        _baseUri = baseUri;
        _icons = new()
        {
            [TrayState.Unknown] = MakeIcon(Color.FromArgb(138, 138, 150)),
            [TrayState.Offline] = MakeIcon(Color.FromArgb(90, 90, 100)),
            [TrayState.Up] = MakeIcon(Color.FromArgb(48, 164, 108)),
            [TrayState.Down] = MakeIcon(Color.FromArgb(229, 72, 77)),
        };

        _statusItem = new ToolStripMenuItem("Connecting...") { Enabled = false };
        _autostartItem = new ToolStripMenuItem("Start with Windows", null, (_, _) => ToggleAutostart())
        {
            Checked = IsAutostartEnabled(),
        };

        var menu = new ContextMenuStrip();
        menu.Items.Add(_statusItem);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Open dashboard", null, (_, _) => OpenDashboard());
        menu.Items.Add("Check now", null, async (_, _) => await PollAsync());
        menu.Items.Add(_autostartItem);
        menu.Items.Add(new ToolStripSeparator());
        menu.Items.Add("Quit", null, (_, _) => ExitThread());

        _tray = new NotifyIcon
        {
            Icon = _icons[TrayState.Unknown],
            Text = "Pulse",
            ContextMenuStrip = menu,
            Visible = true,
        };
        _tray.MouseClick += (_, e) =>
        {
            if (e.Button == MouseButtons.Left) OpenDashboard();
        };

        _timer = new System.Windows.Forms.Timer { Interval = (int)PollInterval.TotalMilliseconds };
        _timer.Tick += async (_, _) => await PollAsync();
        _timer.Start();
        _ = PollAsync();
    }

    private async Task PollAsync()
    {
        if (_polling) return;
        _polling = true;
        try
        {
            var json = await _http.GetStringAsync(new Uri(_baseUri, "/api/summary"));
            var summary = Summary.Parse(json) ?? throw new InvalidDataException("empty response");
            Apply(summary.Down > 0 ? TrayState.Down : TrayState.Up, summary.Describe(), summary.Down);
        }
        catch (Exception e) when (e is HttpRequestException or TaskCanceledException or InvalidDataException or System.Text.Json.JsonException)
        {
            Apply(TrayState.Offline, "Server not reachable", _lastDown);
        }
        finally
        {
            _polling = false;
        }
    }

    private void Apply(TrayState state, string text, int down)
    {
        _statusItem.Text = text;
        // NotifyIcon.Text is limited to 63 characters.
        var tooltip = $"Pulse - {text}";
        _tray.Text = tooltip.Length > 63 ? tooltip[..63] : tooltip;
        _tray.Icon = _icons[state];

        if (state == TrayState.Down && down > _lastDown)
            _tray.ShowBalloonTip(5000, "Pulse", text, ToolTipIcon.Warning);
        else if (state == TrayState.Up && _state == TrayState.Down)
            _tray.ShowBalloonTip(5000, "Pulse", "Everything is back up", ToolTipIcon.Info);
        else if (state == TrayState.Offline && _state is TrayState.Up or TrayState.Down)
            _tray.ShowBalloonTip(5000, "Pulse", $"Lost connection to {_baseUri.Authority}", ToolTipIcon.Error);

        _state = state;
        _lastDown = state == TrayState.Offline ? _lastDown : down;
    }

    private void OpenDashboard()
    {
        Process.Start(new ProcessStartInfo(_baseUri.ToString()) { UseShellExecute = true });
    }

    private static bool IsAutostartEnabled()
    {
        using var key = Registry.CurrentUser.OpenSubKey(AutostartKey);
        return key?.GetValue(AutostartName) is not null;
    }

    private void ToggleAutostart()
    {
        using var key = Registry.CurrentUser.CreateSubKey(AutostartKey);
        if (IsAutostartEnabled())
        {
            key.DeleteValue(AutostartName, throwOnMissingValue: false);
        }
        else
        {
            var exe = Environment.ProcessPath ?? Application.ExecutablePath;
            key.SetValue(AutostartName, $"\"{exe}\" {_baseUri}");
        }
        _autostartItem.Checked = IsAutostartEnabled();
    }

    /// <summary>Draws a 16x16 dot icon in the given colour.</summary>
    private static Icon MakeIcon(Color color)
    {
        using var bmp = new Bitmap(16, 16);
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            using var brush = new SolidBrush(color);
            g.FillEllipse(brush, 2, 2, 12, 12);
        }
        var handle = bmp.GetHicon();
        try
        {
            // Clone so the icon owns its data and the GDI handle can be freed.
            return (Icon)Icon.FromHandle(handle).Clone();
        }
        finally
        {
            DestroyIcon(handle);
        }
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyIcon(IntPtr handle);

    protected override void Dispose(bool disposing)
    {
        if (disposing)
        {
            _timer.Dispose();
            _tray.Visible = false;
            _tray.Dispose();
            _http.Dispose();
            foreach (var icon in _icons.Values) icon.Dispose();
        }
        base.Dispose(disposing);
    }
}
