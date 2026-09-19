using System.Runtime.InteropServices;

namespace SteamContent;

public enum ScStatus : int
{
    Ok = 0,
    NoEvent = 1,
    InvalidArgument = 2,
    InvalidHandle = 3,
    Closed = 4,
    Internal = 5,
    Panic = 6,
    EventOverflow = 7,
}

public sealed class ScNativeException : InvalidOperationException
{
    public ScNativeException(ScStatus status)
        : base($"Native SDK call failed: {status}") => Status = status;

    public ScStatus Status { get; }
}

[StructLayout(LayoutKind.Sequential)]
public struct ScVersion
{
    public ushort Major;
    public ushort Minor;
    public ushort Patch;
    public ushort Reserved;
}

[StructLayout(LayoutKind.Sequential)]
public struct ScEngineOptions
{
    public uint EventCapacity;
}

[StructLayout(LayoutKind.Sequential)]
public struct ScEvent
{
    public uint Kind;
    public ulong Id;
    public ulong Value;
}

internal static partial class Native
{
    private const string Library = "sc_content_ffi";

    [DllImport(Library, EntryPoint = "sc_abi_version", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus AbiVersion(out ScVersion version);

    [DllImport(Library, EntryPoint = "sc_engine_create", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus EngineCreate(in ScEngineOptions options, out ulong engine);

    [DllImport(Library, EntryPoint = "sc_engine_start", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus EngineStart(ulong engine);

    [DllImport(Library, EntryPoint = "sc_engine_close", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus EngineClose(ulong engine);

    [DllImport(Library, EntryPoint = "sc_engine_release", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus EngineRelease(ulong engine);

    [DllImport(Library, EntryPoint = "sc_event_poll", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus EventPoll(ulong engine, out ScEvent value, uint timeoutMs);

    [DllImport(Library, EntryPoint = "sc_stream_preview_create", CallingConvention = CallingConvention.Cdecl)]
    internal static extern unsafe ScStatus StreamPreviewCreate(byte* data, nuint length, out ulong stream);

    [DllImport(Library, EntryPoint = "sc_stream_read", CallingConvention = CallingConvention.Cdecl)]
    internal static extern unsafe ScStatus StreamRead(ulong stream, ulong position, byte* data, nuint capacity, out nuint written);

    [DllImport(Library, EntryPoint = "sc_stream_close", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus StreamClose(ulong stream);

    [DllImport(Library, EntryPoint = "sc_stream_release", CallingConvention = CallingConvention.Cdecl)]
    internal static extern ScStatus StreamRelease(ulong stream);
}

internal sealed class EngineHandle : SafeHandle
{
    internal EngineHandle(ulong value) : base(nint.Zero, true) => SetHandle((nint)value);
    public override bool IsInvalid => handle == nint.Zero;
    protected override bool ReleaseHandle()
    {
        var status = Native.EngineRelease((ulong)handle);
        handle = nint.Zero;
        return status == ScStatus.Ok;
    }
    internal ulong Value => (ulong)handle;
}

internal sealed class StreamHandle : SafeHandle
{
    internal StreamHandle(ulong value) : base(nint.Zero, true) => SetHandle((nint)value);
    public override bool IsInvalid => handle == nint.Zero;
    protected override bool ReleaseHandle()
    {
        var status = Native.StreamRelease((ulong)handle);
        handle = nint.Zero;
        return status == ScStatus.Ok;
    }
    internal ulong Value => (ulong)handle;
}

/// Managed lifetime wrapper for the preview native engine seam.
public sealed class SteamContentEngine : IDisposable
{
    private readonly EngineHandle _handle;

    private SteamContentEngine(EngineHandle handle) => _handle = handle;

    public static SteamContentEngine Create(uint eventCapacity = 64)
    {
        var options = new ScEngineOptions { EventCapacity = eventCapacity };
        ThrowIfFailed(Native.AbiVersion(out var version));
        if (version.Major != 0) throw new NotSupportedException($"Unsupported ABI major {version.Major}");
        var status = Native.EngineCreate(in options, out var handle);
        ThrowIfFailed(status);
        return new SteamContentEngine(new EngineHandle(handle));
    }

    public void Start() => ThrowIfFailed(Native.EngineStart(_handle.Value));

    public bool TryPoll(out ScEvent value, uint timeoutMs = 0)
    {
        var status = Native.EventPoll(_handle.Value, out value, timeoutMs);
        if (status == ScStatus.NoEvent) return false;
        ThrowIfFailed(status);
        return true;
    }

    public void Dispose()
    {
        if (_handle.IsInvalid) return;
        Native.EngineClose(_handle.Value);
        _handle.Dispose();
        GC.SuppressFinalize(this);
    }

    internal static void ThrowIfFailed(ScStatus status)
    {
        if (status != ScStatus.Ok) throw new ScNativeException(status);
    }
}

/// Managed lifetime wrapper for the caller-buffer preview stream ABI.
public sealed class SteamContentPreviewStream : IDisposable
{
    private readonly StreamHandle _handle;

    private SteamContentPreviewStream(StreamHandle handle) => _handle = handle;

    public static SteamContentPreviewStream Create(byte[] data)
    {
        ArgumentNullException.ThrowIfNull(data);
        unsafe
        {
            fixed (byte* pointer = data)
            {
                SteamContentEngine.ThrowIfFailed(Native.StreamPreviewCreate(pointer, (nuint)data.Length, out var handle));
                return new SteamContentPreviewStream(new StreamHandle(handle));
            }
        }
    }

    public int ReadAt(ulong position, Span<byte> destination)
    {
        unsafe
        {
            fixed (byte* pointer = destination)
            {
                SteamContentEngine.ThrowIfFailed(
                    Native.StreamRead(_handle.Value, position, pointer, (nuint)destination.Length, out var written));
                return checked((int)written);
            }
        }
    }

    public void Dispose()
    {
        if (_handle.IsInvalid) return;
        SteamContentEngine.ThrowIfFailed(Native.StreamClose(_handle.Value));
        _handle.Dispose();
        GC.SuppressFinalize(this);
    }
}
