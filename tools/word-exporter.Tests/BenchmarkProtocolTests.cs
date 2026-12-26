using System.Text.Json;
using NUnit.Framework;
using Shouldly;

namespace Rocx.WordExporter.Tests
{
    /// <summary>
    /// Unit tests for <see cref="WordOutcomeClassifier"/> and NDJSON protocol DTO compatibility.
    /// </summary>
    [TestFixture]
    public sealed class BenchmarkProtocolTests
    {
        /// <summary>
        /// Legacy fidelity export requests without a mode field continue parsing cleanly.
        /// </summary>
        [Test]
        public void ParseRequest_ShouldSupportLegacyExportPayload()
        {
            string json = "{\"input\":\"C:\\\\doc.docx\",\"output\":\"C:\\\\out.pdf\",\"allow_recycle\":false}";

            BenchmarkRequest? parsed = WordOutcomeClassifier.ParseRequest(json);

            parsed.ShouldNotBeNull();
            WordOutcomeClassifier.IsBenchmarkRequest(parsed!).ShouldBeFalse();
            parsed!.Input.ShouldBe("C:\\doc.docx");
            parsed.Output.ShouldBe("C:\\out.pdf");
            parsed.AllowRecycle.ShouldBe(false);
        }

        /// <summary>
        /// Benchmark requests deserialize all timing and watchdog options accurately.
        /// </summary>
        [Test]
        public void ParseRequest_ShouldDeserializeBenchmarkPayload()
        {
            string json = "{\"mode\":\"benchmark\",\"input\":\"a.docx\",\"out_docx\":\"b.docx\",\"out_pdf\":\"c.pdf\",\"max_exports_per_instance\":50,\"dialog_grace_ms\":3000,\"measure_paginate\":true}";

            BenchmarkRequest? parsed = WordOutcomeClassifier.ParseRequest(json);

            parsed.ShouldNotBeNull();
            WordOutcomeClassifier.IsBenchmarkRequest(parsed!).ShouldBeTrue();
            parsed!.OutDocx.ShouldBe("b.docx");
            parsed.OutPdf.ShouldBe("c.pdf");
            parsed.MaxExportsPerInstance.ShouldBe(50);
            parsed.DialogGraceMs.ShouldBe(3000);
            parsed.MeasurePaginate.ShouldBe(true);
        }

        /// <summary>
        /// Benchmark responses round-trip timing fields and outcome codes via source-generated JSON.
        /// </summary>
        [Test]
        public void SerializeResponse_ShouldEmitExpectedJsonFields()
        {
            BenchmarkResponse response = new BenchmarkResponse
            {
                Ok                  = true,
                Outcome             = BenchmarkOutcomes.Ok,
                WordPid             = 1234,
                WordVersion         = "16.0 (20625)",
                OpenMs              = 12.5,
                SaveDocxMs          = 34.25,
                ExportPdfMs         = 56.75,
                CloseMs             = 1.5,
                WorkingSetBytes     = 1024,
                PeakWorkingSetBytes = 2048,
            };

            string json = WordOutcomeClassifier.SerializeResponse(response);

            using JsonDocument doc = JsonDocument.Parse(json);

            doc.RootElement.GetProperty("ok").GetBoolean().ShouldBeTrue();
            doc.RootElement.GetProperty("outcome").GetString().ShouldBe("ok");
            doc.RootElement.GetProperty("word_pid").GetInt32().ShouldBe(1234);
            doc.RootElement.GetProperty("open_ms").GetDouble().ShouldBe(12.5);
            doc.RootElement.GetProperty("save_docx_ms").GetDouble().ShouldBe(34.25);
            doc.RootElement.GetProperty("export_pdf_ms").GetDouble().ShouldBe(56.75);
        }

        /// <summary>
        /// Error messages and HRESULTs map to the expected normalized outcomes.
        /// </summary>
        /// <param name="hResult">COM HRESULT code.</param>
        /// <param name="message">Simulated Word error message.</param>
        /// <param name="expected">Expected outcome code.</param>
        [TestCase(0, "The password is incorrect.", BenchmarkOutcomes.Encrypted)]
        [TestCase(unchecked((int)0x800A148B), "Access denied", BenchmarkOutcomes.Encrypted)]
        [TestCase(unchecked((int)0x800A1401), "The author of this document has set permissions that don't allow the content to be re-used.", BenchmarkOutcomes.Encrypted)]
        [TestCase(0, "The file appears to be corrupted.", BenchmarkOutcomes.UnsupportedOrCorrupt)]
        [TestCase(unchecked((int)0x800A16A9), "Open failed", BenchmarkOutcomes.UnsupportedOrCorrupt)]
        [TestCase(unchecked((int)0x800A141F), "Word was unable to read this document. It may be corrupt.", BenchmarkOutcomes.UnsupportedOrCorrupt)]
        [TestCase(unchecked((int)0x800A18A0), "You are attempting to open a file type that is blocked by your File Block settings in the Trust Center.", BenchmarkOutcomes.UnsupportedOrCorrupt)]
        [TestCase(unchecked((int)0x800706BE), "The remote procedure call failed.", BenchmarkOutcomes.ComError)]
        public void ClassifyError_ShouldMapExpectedOutcome(int hResult, string message, string expected)
        {
            string actual = WordOutcomeClassifier.ClassifyError(hResult, message);

            actual.ShouldBe(expected);
        }

        /// <summary>
        /// Password modal titles classify as encrypted while other modals classify as modal_blocked.
        /// </summary>
        [Test]
        public void ClassifyDialogCaption_ShouldDistinguishPasswordPrompts()
        {
            WordOutcomeClassifier.ClassifyDialogCaption("Password").ShouldBe(BenchmarkOutcomes.Encrypted);
            WordOutcomeClassifier.ClassifyDialogCaption("Microsoft Word - Encrypted File").ShouldBe(BenchmarkOutcomes.Encrypted);
            WordOutcomeClassifier.ClassifyDialogCaption("Convert File").ShouldBe(BenchmarkOutcomes.ModalBlocked);
            WordOutcomeClassifier.ClassifyDialogCaption(null).ShouldBe(BenchmarkOutcomes.ModalBlocked);
        }

        /// <summary>
        /// Watchdog class filter matches known Word blocking dialog classes only.
        /// </summary>
        [Test]
        public void IsBlockingModalClass_ShouldMatchKnownDialogClasses()
        {
            WordDialogWatchdog.IsBlockingModalClass("#32770").ShouldBeTrue();
            WordDialogWatchdog.IsBlockingModalClass("NUIDialog").ShouldBeTrue();
            WordDialogWatchdog.IsBlockingModalClass("bosa_sdm_msword").ShouldBeTrue();
            WordDialogWatchdog.IsBlockingModalClass("OpusApp").ShouldBeFalse();
            WordDialogWatchdog.IsBlockingModalClass("").ShouldBeFalse();
        }
    }
}
