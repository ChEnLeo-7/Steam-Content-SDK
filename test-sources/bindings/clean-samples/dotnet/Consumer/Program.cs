using SteamContent;

using var engine = SteamContentEngine.Create(8);
engine.Start();
if (engine.TryPoll(out _, 0)) throw new InvalidOperationException("unexpected event");

using var stream = SteamContentPreviewStream.Create("clean consumer"u8.ToArray());
Span<byte> output = stackalloc byte[5];
if (stream.ReadAt(0, output) != output.Length) throw new InvalidOperationException("short read");
if (!output.SequenceEqual("clean"u8)) throw new InvalidOperationException("unexpected bytes");

Console.WriteLine("clean .NET consumer passed");
