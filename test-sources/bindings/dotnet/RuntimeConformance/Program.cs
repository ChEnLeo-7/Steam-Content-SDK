using SteamContent;

static void Check(bool condition, string message)
{
    if (!condition) throw new InvalidOperationException($"conformance check failed: {message}");
}

static void CheckStatus(Action action, ScStatus expected)
{
    try
    {
        action();
        throw new InvalidOperationException($"expected native status {expected}");
    }
    catch (ScNativeException error)
    {
        Check(error.Status == expected, $"expected {expected}, got {error.Status}");
    }
}

var engine = SteamContentEngine.Create();
engine.Start();
Check(!engine.TryPoll(out _, 0), "empty event queue maps NoEvent to false");

var payload = "managed caller buffer"u8.ToArray();
var stream = SteamContentPreviewStream.Create(payload);
var output = new byte[7];
Check(stream.ReadAt(8, output) == output.Length, "stream read returns caller buffer length");
Check(output.SequenceEqual(payload.AsSpan(8, output.Length).ToArray()), "stream bytes match native payload");
stream.Dispose();
stream.Dispose();

engine.Dispose();
engine.Dispose();
CheckStatus(() => engine.TryPoll(out _, 0), ScStatus.InvalidHandle);

Console.WriteLine("dotnet runtime conformance passed: ABI load, lifecycle, event status, stream read, disposal, invalid status");
