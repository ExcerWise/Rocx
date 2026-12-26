using Moq;
using NUnit.Framework;
using Shouldly;

namespace Rocx.WordExporter.Tests
{
    /// <summary>
    /// Unit tests for <see cref="WordRegistryGuard"/> backup and restore behavior.
    /// </summary>
    [TestFixture]
    public sealed class WordRegistryGuardTests
    {
        /// <summary>
        /// When no prior registry value exists, disposing deletes the temporarily added DWORD.
        /// </summary>
        [Test]
        public void Dispose_ShouldDeleteValue_WhenAbsentBeforeActivation()
        {
            Mock<IRegistryValueStore> store = new Mock<IRegistryValueStore>();

            store.Setup(s => s.GetValue(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue))
                .Returns((object?)null);

            using (WordRegistryGuard guard = new WordRegistryGuard(store.Object))
            {
                store.Verify(
                    s => s.SetDword(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue, 1),
                    Times.Once);
            }

            store.Verify(
                s => s.DeleteValue(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue),
                Times.Once);
        }

        /// <summary>
        /// When a prior DWORD value existed, disposing restores that exact value.
        /// </summary>
        [Test]
        public void Dispose_ShouldRestorePriorDword_WhenPresentBeforeActivation()
        {
            Mock<IRegistryValueStore> store = new Mock<IRegistryValueStore>();

            store.Setup(s => s.GetValue(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue))
                .Returns(0);

            using (WordRegistryGuard guard = new WordRegistryGuard(store.Object))
            {
                store.Verify(
                    s => s.SetDword(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue, 1),
                    Times.Once);
            }

            store.Verify(
                s => s.SetDword(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue, 0),
                Times.Once);
            store.Verify(
                s => s.DeleteValue(It.IsAny<string>(), It.IsAny<string>()),
                Times.Never);
        }

        /// <summary>
        /// Disposing multiple times restores the value only once.
        /// </summary>
        [Test]
        public void Dispose_ShouldBeIdempotent()
        {
            Mock<IRegistryValueStore> store = new Mock<IRegistryValueStore>();

            store.Setup(s => s.GetValue(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue))
                .Returns((object?)null);

            WordRegistryGuard guard = new WordRegistryGuard(store.Object);

            guard.Dispose();
            guard.Dispose();

            store.Verify(
                s => s.DeleteValue(WordRegistryGuard.WordOptionsSubKey, WordRegistryGuard.DisableConvertPdfWarningValue),
                Times.Once);
        }
    }
}
