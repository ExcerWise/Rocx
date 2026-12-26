using System;
using System.Runtime.Versioning;
using Microsoft.Win32;

namespace Rocx.WordExporter
{
    /// <summary>
    /// Abstraction over registry DWORD value reads, writes, and deletions for testability.
    /// </summary>
    internal interface IRegistryValueStore
    {
        /// <summary>
        /// Reads the current value at <paramref name="subKeyPath"/> and <paramref name="valueName"/>,
        /// or returns null if the key or value does not exist.
        /// </summary>
        /// <param name="subKeyPath">Relative path under HKCU.</param>
        /// <param name="valueName">Registry value name.</param>
        /// <returns>The existing value object, or null if absent.</returns>
        object? GetValue(string subKeyPath, string valueName);

        /// <summary>
        /// Writes a 32-bit DWORD value at <paramref name="subKeyPath"/> and <paramref name="valueName"/>.
        /// </summary>
        /// <param name="subKeyPath">Relative path under HKCU.</param>
        /// <param name="valueName">Registry value name.</param>
        /// <param name="value">DWORD value to store.</param>
        void SetDword(string subKeyPath, string valueName, int value);

        /// <summary>
        /// Restores an arbitrary previously read value at <paramref name="subKeyPath"/> and <paramref name="valueName"/>.
        /// </summary>
        /// <param name="subKeyPath">Relative path under HKCU.</param>
        /// <param name="valueName">Registry value name.</param>
        /// <param name="value">Original registry value to restore.</param>
        void SetValue(string subKeyPath, string valueName, object value);

        /// <summary>
        /// Deletes the value named <paramref name="valueName"/> under <paramref name="subKeyPath"/> if present.
        /// </summary>
        /// <param name="subKeyPath">Relative path under HKCU.</param>
        /// <param name="valueName">Registry value name.</param>
        void DeleteValue(string subKeyPath, string valueName);
    }

    /// <summary>
    /// Windows HKCU registry store backing <see cref="WordRegistryGuard"/>.
    /// </summary>
    [SupportedOSPlatform("windows")]
    internal sealed class WindowsRegistryValueStore : IRegistryValueStore
    {
        /// <inheritdoc />
        public object? GetValue(string subKeyPath, string valueName)
        {
            using RegistryKey? key = Registry.CurrentUser.OpenSubKey(subKeyPath, writable: false);

            return key?.GetValue(valueName, null, RegistryValueOptions.DoNotExpandEnvironmentNames);
        }

        /// <inheritdoc />
        public void SetDword(string subKeyPath, string valueName, int value)
        {
            using RegistryKey key = Registry.CurrentUser.CreateSubKey(subKeyPath, writable: true);

            key.SetValue(valueName, value, RegistryValueKind.DWord);
        }

        /// <inheritdoc />
        public void SetValue(string subKeyPath, string valueName, object value)
        {
            using RegistryKey key = Registry.CurrentUser.CreateSubKey(subKeyPath, writable: true);

            key.SetValue(valueName, value);
        }

        /// <inheritdoc />
        public void DeleteValue(string subKeyPath, string valueName)
        {
            using RegistryKey? key = Registry.CurrentUser.OpenSubKey(subKeyPath, writable: true);

            if (key != null && key.GetValue(valueName) != null)
            {
                key.DeleteValue(valueName, throwOnMissingValue: false);
            }
        }
    }

    /// <summary>
    /// Temporarily sets Word's <c>DisableConvertPdfWarning</c> HKCU flag and restores the prior state on dispose.
    /// </summary>
    internal sealed class WordRegistryGuard : IDisposable
    {
        /// <summary>
        /// HKCU subkey path for Microsoft Word 16.0 options.
        /// </summary>
        public const string WordOptionsSubKey = @"Software\Microsoft\Office\16.0\Word\Options";

        /// <summary>
        /// Registry value name suppressing Word's PDF Reflow conversion confirmation dialog.
        /// </summary>
        public const string DisableConvertPdfWarningValue = "DisableConvertPdfWarning";

        private readonly IRegistryValueStore store;
        private readonly bool hadPriorValue;
        private readonly object? priorValue;
        private bool disposed;

        /// <summary>
        /// Initializes a new <see cref="WordRegistryGuard"/> using the specified value store.
        /// </summary>
        /// <param name="store">Registry value store used to back up, set, and restore the flag.</param>
        public WordRegistryGuard(IRegistryValueStore store)
        {
            this.store = store ?? throw new ArgumentNullException(nameof(store));

            priorValue    = this.store.GetValue(WordOptionsSubKey, DisableConvertPdfWarningValue);
            hadPriorValue = priorValue != null;

            this.store.SetDword(WordOptionsSubKey, DisableConvertPdfWarningValue, 1);
        }

        /// <summary>
        /// Creates a live Windows registry guard when running on Windows, or returns null on other platforms.
        /// </summary>
        /// <returns>An active <see cref="WordRegistryGuard"/>, or null if unsupported.</returns>
        public static WordRegistryGuard? TryActivateWindows()
        {
            if (!OperatingSystem.IsWindows())
            {
                return null;
            }

            try
            {
                return new WordRegistryGuard(new WindowsRegistryValueStore());
            }
            catch
            {
                return null;
            }
        }

        /// <summary>
        /// Restores the original <c>DisableConvertPdfWarning</c> value or removes it if previously absent.
        /// </summary>
        public void Dispose()
        {
            if (disposed)
            {
                return;
            }

            disposed = true;

            try
            {
                if (hadPriorValue && priorValue != null)
                {
                    if (priorValue is int dwordValue)
                    {
                        store.SetDword(WordOptionsSubKey, DisableConvertPdfWarningValue, dwordValue);
                    }
                    else
                    {
                        store.SetValue(WordOptionsSubKey, DisableConvertPdfWarningValue, priorValue);
                    }
                }
                else
                {
                    store.DeleteValue(WordOptionsSubKey, DisableConvertPdfWarningValue);
                }
            }
            catch
            {
            }
        }
    }
}
