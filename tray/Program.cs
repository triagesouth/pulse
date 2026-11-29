namespace PulseTray;

internal static class Program
{
    [STAThread]
    private static void Main(string[] args)
    {
        // Only one tray icon per user.
        using var mutex = new Mutex(true, "PulseTray.SingleInstance", out var firstInstance);
        if (!firstInstance) return;

        var url = args.FirstOrDefault()
                  ?? Environment.GetEnvironmentVariable("PULSE_URL")
                  ?? "http://127.0.0.1:7070";

        if (!Uri.TryCreate(url, UriKind.Absolute, out var baseUri) ||
            (baseUri.Scheme != Uri.UriSchemeHttp && baseUri.Scheme != Uri.UriSchemeHttps))
        {
            MessageBox.Show($"\"{url}\" is not a valid server URL.", "Pulse", MessageBoxButtons.OK, MessageBoxIcon.Error);
            return;
        }

        ApplicationConfiguration.Initialize();
        Application.Run(new TrayContext(baseUri));
    }
}
