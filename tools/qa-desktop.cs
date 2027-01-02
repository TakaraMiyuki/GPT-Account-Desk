using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

namespace DeskQa {
    public static class Desktop {
        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct Startup {
            public int Size;
            public string Reserved, Desktop, Title;
            public int X, Y, Width, Height, Columns, Rows, Fill, Flags;
            public short Show, ReservedSize;
            public IntPtr ReservedData, Input, Output, Error;
        }
        [StructLayout(LayoutKind.Sequential)]
        struct ProcessInfo {
            public IntPtr Process, Thread;
            public int Pid, Tid;
        }

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern IntPtr CreateDesktop(string name, IntPtr device, IntPtr mode, int flags, int access, IntPtr security);
        [DllImport("user32.dll")] static extern bool CloseDesktop(IntPtr desktop);
        [DllImport("user32.dll")] static extern IntPtr GetThreadDesktop(int thread);
        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool GetUserObjectInformation(IntPtr handle, int index, StringBuilder buffer, int bytes, out int needed);
        [DllImport("kernel32.dll")] static extern int GetCurrentThreadId();
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        static extern bool CreateProcess(string exe, StringBuilder command, IntPtr process, IntPtr thread,
            bool inherit, int flags, IntPtr env, string cwd, ref Startup startup, out ProcessInfo info);
        [DllImport("kernel32.dll", SetLastError = true)] static extern uint WaitForSingleObject(IntPtr handle, uint ms);
        [DllImport("kernel32.dll", SetLastError = true)] static extern bool GetExitCodeProcess(IntPtr process, out int code);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string title);
        [DllImport("user32.dll")] static extern int GetWindowThreadProcessId(IntPtr window, out int pid);
        [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
        [DllImport("user32.dll")] static extern bool IsHungAppWindow(IntPtr window);

        // Process.MainWindowTitle can be empty on a non-input desktop. Use the
        // same title lookup as window_behavior::activate_existing, scoped to the fixture PID.
        public static bool ClientVisible(int processId, string title) {
            string current = Name();
            if (!current.StartsWith("DeskQA-") || current != Environment.GetEnvironmentVariable("ACCOUNT_DESK_QA_DESKTOP"))
                throw new InvalidOperationException("Not on the private test desktop.");
            IntPtr window = IntPtr.Zero;
            while ((window = FindWindowEx(IntPtr.Zero, window, null, title)) != IntPtr.Zero) {
                int pid;
                GetWindowThreadProcessId(window, out pid);
                if (pid == processId) {
                    if (IsHungAppWindow(window)) throw new InvalidOperationException("Test client is not responding.");
                    return IsWindowVisible(window);
                }
            }
            throw new InvalidOperationException("Test client window not found.");
        }

        public static string Name() {
            var text = new StringBuilder(256);
            int needed;
            if (!GetUserObjectInformation(GetThreadDesktop(GetCurrentThreadId()), 2, text, 512, out needed))
                throw new Win32Exception();
            return text.ToString();
        }

        public static int Run(string name, string exe, string cwd, string encoded) {
            // Never switch the interactive desktop, even if initialization fails.
            var desktop = CreateDesktop(name, IntPtr.Zero, IntPtr.Zero, 0, 0x1ff, IntPtr.Zero);
            if (desktop == IntPtr.Zero) throw new Win32Exception();
            try {
                var start = new Startup { Size = Marshal.SizeOf(typeof(Startup)), Desktop = name, Flags = 1, Show = 0 };
                ProcessInfo child;
                var command = new StringBuilder("\"" + exe + "\" -NoLogo -NoProfile -NonInteractive -EncodedCommand " + encoded);
                if (!CreateProcess(exe, command, IntPtr.Zero, IntPtr.Zero, false, 0x08000000,
                    IntPtr.Zero, cwd, ref start, out child)) throw new Win32Exception();
                try {
                    int code;
                    if (WaitForSingleObject(child.Process, uint.MaxValue) != 0 ||
                        !GetExitCodeProcess(child.Process, out code)) throw new Win32Exception();
                    return code;
                } finally {
                    CloseHandle(child.Thread);
                    CloseHandle(child.Process);
                }
            } finally {
                CloseDesktop(desktop);
            }
        }
    }
}
