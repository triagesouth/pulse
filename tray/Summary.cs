using System.Text.Json;

namespace PulseTray;

/// <summary>Response of GET /api/summary.</summary>
public sealed record Summary(int Total, int Up, int Down, int Pending, int Paused)
{
    private static readonly JsonSerializerOptions Json = new() { PropertyNameCaseInsensitive = true };

    public static Summary? Parse(string json) => JsonSerializer.Deserialize<Summary>(json, Json);

    public string Describe() => this switch
    {
        { Total: 0 } => "No monitors yet",
        { Down: > 0 } => $"{Down} of {Total - Paused} down",
        { Pending: > 0, Up: 0 } => "Waiting for first checks",
        _ => $"All {Total - Paused} up",
    };
}

public enum TrayState
{
    Unknown,
    Up,
    Down,
    Offline,
}
