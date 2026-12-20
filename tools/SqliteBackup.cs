using System;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

// The packaging tool uses the Windows SQLite library, not the Bot process.
public static class SqliteBackupNative
{
    private const int Ok = 0;
    private const int Busy = 5;
    private const int Locked = 6;
    private const int Done = 101;
    private const int OpenReadOnly = 0x00000001;
    private const int OpenReadWrite = 0x00000002;

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int sqlite3_open_v2(byte[] filename, out IntPtr db, int flags, IntPtr vfs);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int sqlite3_close_v2(IntPtr db);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int sqlite3_busy_timeout(IntPtr db, int milliseconds);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr sqlite3_backup_init(IntPtr destination, byte[] destinationName, IntPtr source, byte[] sourceName);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int sqlite3_backup_step(IntPtr backup, int pages);

    [DefaultDllImportSearchPaths(DllImportSearchPath.System32)]
    [DllImport("winsqlite3.dll", CallingConvention = CallingConvention.Cdecl)]
    private static extern int sqlite3_backup_finish(IntPtr backup);

    private static byte[] Utf8(string value)
    {
        return Encoding.UTF8.GetBytes(value + "\0");
    }

    public static void Create(string sourcePath, string destinationPath)
    {
        IntPtr source = IntPtr.Zero;
        IntPtr destination = IntPtr.Zero;
        IntPtr backup = IntPtr.Zero;

        try
        {
            int result = sqlite3_open_v2(Utf8(sourcePath), out source, OpenReadOnly, IntPtr.Zero);
            if (result != Ok) throw new IOException("Cannot open source SQLite database (code " + result + ").");
            sqlite3_busy_timeout(source, 5000);

            // CreateNew refuses to overwrite even if an output path appears concurrently.
            using (File.Open(destinationPath, FileMode.CreateNew, FileAccess.Write, FileShare.None)) { }
            result = sqlite3_open_v2(Utf8(destinationPath), out destination, OpenReadWrite, IntPtr.Zero);
            if (result != Ok) throw new IOException("Cannot open destination SQLite database (code " + result + ").");
            sqlite3_busy_timeout(destination, 5000);

            backup = sqlite3_backup_init(destination, Utf8("main"), source, Utf8("main"));
            if (backup == IntPtr.Zero) throw new IOException("Cannot initialize SQLite backup.");
            Stopwatch wait = Stopwatch.StartNew();
            while (true)
            {
                result = sqlite3_backup_step(backup, 128);
                if (result == Done) break;
                if (result == Ok) continue;
                if ((result == Busy || result == Locked) && wait.Elapsed < TimeSpan.FromSeconds(5))
                {
                    Thread.Sleep(100);
                    continue;
                }
                throw new IOException("SQLite backup failed (code " + result + ").");
            }
            result = sqlite3_backup_finish(backup);
            backup = IntPtr.Zero;
            if (result != Ok) throw new IOException("Cannot finish SQLite backup (code " + result + ").");
        }
        finally
        {
            if (backup != IntPtr.Zero) sqlite3_backup_finish(backup);
            if (destination != IntPtr.Zero) sqlite3_close_v2(destination);
            if (source != IntPtr.Zero) sqlite3_close_v2(source);
        }
    }
}
