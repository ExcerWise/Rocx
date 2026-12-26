using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace Rocx.WordExporter
{
    /// <summary>
    /// Snapshot of a detected blocking modal dialog owned by a Word process.
    /// </summary>
    internal sealed class DetectedModalDialog
    {
        /// <summary>
        /// Initializes a new <see cref="DetectedModalDialog"/> instance.
        /// </summary>
        /// <param name="className">Win32 window class name.</param>
        /// <param name="title">Window title or caption text.</param>
        public DetectedModalDialog(string className, string title)
        {
            ClassName = className;
            Title     = title;
        }

        /// <summary>
        /// Gets the Win32 window class name.
        /// </summary>
        public string ClassName { get; }

        /// <summary>
        /// Gets the captured window caption.
        /// </summary>
        public string Title { get; }
    }

    /// <summary>
    /// Watches a managed <c>WINWORD.EXE</c> process for blocking modal dialogs and terminates it
    /// if a modal stays visible longer than the configured grace period.
    /// </summary>
    internal sealed class WordDialogWatchdog : IDisposable
    {
        private const int PollIntervalMs = 200;

        private static readonly HashSet<string> BlockingClasses = new HashSet<string>(StringComparer.OrdinalIgnoreCase)
        {
            "#32770",
            "NUIDialog",
            "bosa_sdm_msword",
        };

        private readonly int targetPid;
        private readonly int graceMs;
        private readonly ManualResetEventSlim stopEvent = new ManualResetEventSlim(false);
        private readonly Thread workerThread;
        private volatile bool triggered;
        private volatile string? capturedTitle;
        private volatile string? capturedOutcome;

        /// <summary>
        /// Initializes and starts watching <paramref name="wordPid"/> for blocking modal dialogs.
        /// </summary>
        /// <param name="wordPid">OS process ID of the managed WINWORD.EXE instance.</param>
        /// <param name="dialogGraceMs">Milliseconds a modal may persist before killing Word.</param>
        public WordDialogWatchdog(int wordPid, int dialogGraceMs)
        {
            targetPid    = wordPid;
            graceMs      = Math.Max(500, dialogGraceMs);
            workerThread = new Thread(WatchLoop)
            {
                IsBackground = true,
                Name         = $"WordDialogWatchdog-{wordPid}",
            };

            if (OperatingSystem.IsWindows())
            {
                workerThread.Start();
            }
        }

        /// <summary>
        /// Gets a value indicating whether the watchdog terminated Word for a blocking dialog.
        /// </summary>
        public bool WasTriggered => triggered;

        /// <summary>
        /// Gets the captured caption of the blocking modal dialog, if triggered.
        /// </summary>
        public string? DialogTitle => capturedTitle;

        /// <summary>
        /// Gets the classified outcome code for the blocking dialog, if triggered.
        /// </summary>
        public string? DetectedOutcome => capturedOutcome;

        /// <summary>
        /// Returns true when <paramref name="className"/> identifies a Word modal dialog window.
        /// </summary>
        /// <param name="className">Win32 window class name.</param>
        /// <returns>True for known blocking modal classes.</returns>
        public static bool IsBlockingModalClass(string? className)
        {
            if (string.IsNullOrWhiteSpace(className))
            {
                return false;
            }

            return BlockingClasses.Contains(className.Trim());
        }

        /// <inheritdoc />
        public void Dispose()
        {
            stopEvent.Set();

            if (workerThread.IsAlive)
            {
                workerThread.Join(1000);
            }

            stopEvent.Dispose();
        }

        private void WatchLoop()
        {
            Stopwatch? dialogTimer = null;
            string? activeTitle = null;

            while (!stopEvent.Wait(PollIntervalMs))
            {
                DetectedModalDialog? modal = FindVisibleModalForPid(targetPid);

                if (modal == null)
                {
                    dialogTimer = null;
                    activeTitle = null;
                    continue;
                }

                if (dialogTimer == null || !string.Equals(activeTitle, modal.Title, StringComparison.Ordinal))
                {
                    dialogTimer = Stopwatch.StartNew();
                    activeTitle = modal.Title;
                    continue;
                }

                if (dialogTimer.ElapsedMilliseconds >= graceMs)
                {
                    capturedTitle   = modal.Title;
                    capturedOutcome = WordOutcomeClassifier.ClassifyDialogCaption(modal.Title);
                    triggered       = true;

                    KillProcessSafely(targetPid);

                    return;
                }
            }
        }

        private static DetectedModalDialog? FindVisibleModalForPid(int pid)
        {
            DetectedModalDialog? found = null;

            EnumWindows((hwnd, _) =>
            {
                if (!IsWindowVisible(hwnd))
                {
                    return true;
                }

                GetWindowThreadProcessId(hwnd, out uint windowPid);

                if (windowPid != unchecked((uint)pid))
                {
                    return true;
                }

                string className = ReadWindowClass(hwnd);

                if (!IsBlockingModalClass(className))
                {
                    return true;
                }

                string title = ReadWindowTitle(hwnd);

                found = new DetectedModalDialog(className, title);

                return false;
            }, IntPtr.Zero);

            return found;
        }

        private static string ReadWindowClass(IntPtr hwnd)
        {
            StringBuilder buffer = new StringBuilder(128);
            int length = GetClassName(hwnd, buffer, buffer.Capacity);

            if (length <= 0)
            {
                return string.Empty;
            }

            return buffer.ToString();
        }

        private static string ReadWindowTitle(IntPtr hwnd)
        {
            int length = GetWindowTextLength(hwnd);

            if (length <= 0)
            {
                return string.Empty;
            }

            StringBuilder buffer = new StringBuilder(Math.Min(length + 1, 512));
            int copied = GetWindowText(hwnd, buffer, buffer.Capacity);

            if (copied <= 0)
            {
                return string.Empty;
            }

            return buffer.ToString().Trim();
        }

        private static void KillProcessSafely(int pid)
        {
            try
            {
                using Process proc = Process.GetProcessById(pid);

                proc.Kill(entireProcessTree: true);
                proc.WaitForExit(3000);
            }
            catch
            {
            }
        }

        private delegate bool EnumWindowsProc(IntPtr hwnd, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool IsWindowVisible(IntPtr hwnd);

        [DllImport("user32.dll")]
        private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint lpdwProcessId);

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern int GetClassName(IntPtr hwnd, StringBuilder lpClassName, int nMaxCount);

        [DllImport("user32.dll", CharSet = CharSet.Unicode)]
        private static extern int GetWindowTextLength(IntPtr hwnd);

        [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern int GetWindowText(IntPtr hwnd, StringBuilder lpString, int nMaxCount);
    }
}
