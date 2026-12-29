package dev.rocx.dialogs

import androidx.compose.ui.unit.LayoutDirection
import dev.rocx.a11y.A11yTreeParser
import dev.rocx.a11y.LocaleSyncHelper
import dev.rocx.proofing.PackChecksumVerifier
import dev.rocx.recovery.AutoRecoverCoordinator
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.file.Files
import java.time.ZoneId

class DialogsAndProofingTest {
    @Test
    fun pageMarginsRequireValidLocaleNumbers() {
        assertEquals(145, marginTwips("7,25"))
        assertEquals(145, marginTwips("7.25"))
        listOf("", "NaN", "-3", "1.2.3", "10000", "Infinity").forEach { assertNull(marginTwips(it)) }
    }

    @Test
    fun dialogSlotRouterMapsAllDesktopDialogSlotsAndRejectsUnknown() {
        assertEquals(ActiveTabletDialog.Font, DialogSlotRouter.dialogForSlotId("font.dialog"))
        assertEquals(ActiveTabletDialog.Font, DialogSlotRouter.dialogForSlotId("format.font"))
        assertEquals(ActiveTabletDialog.Paragraph, DialogSlotRouter.dialogForSlotId("paragraph.dialog"))
        assertEquals(ActiveTabletDialog.Paragraph, DialogSlotRouter.dialogForSlotId("format.paragraph"))
        assertEquals(ActiveTabletDialog.Tabs, DialogSlotRouter.dialogForSlotId("format.tabs"))
        assertEquals(ActiveTabletDialog.BordersAndShading, DialogSlotRouter.dialogForSlotId("format.bordersAndShading"))
        assertEquals(ActiveTabletDialog.PageSetup, DialogSlotRouter.dialogForSlotId("layout.pageSetup"))
        assertEquals(ActiveTabletDialog.PageBorders, DialogSlotRouter.dialogForSlotId("design.pageBorders"))
        assertEquals(ActiveTabletDialog.StylesManager, DialogSlotRouter.dialogForSlotId("styles.manage"))
        assertEquals(ActiveTabletDialog.NewOrModifyStyle(null), DialogSlotRouter.dialogForSlotId("styles.new"))
        assertEquals(ActiveTabletDialog.NewOrModifyStyle("Normal"), DialogSlotRouter.dialogForSlotId("styles.modify"))
        assertEquals(ActiveTabletDialog.TableStyle, DialogSlotRouter.dialogForSlotId("table.editTableStyle"))
        assertEquals(ActiveTabletDialog.MultilevelList, DialogSlotRouter.dialogForSlotId("paragraph.multilevelList"))
        assertEquals(ActiveTabletDialog.DropCap, DialogSlotRouter.dialogForSlotId("insert.dropCap"))
        assertEquals(ActiveTabletDialog.LineNumbers, DialogSlotRouter.dialogForSlotId("layout.lineNumbers"))

        assertEquals(ActiveTabletDialog.InsertTable, DialogSlotRouter.dialogForSlotId("insert.table"))
        assertEquals(ActiveTabletDialog.ImageProperties, DialogSlotRouter.dialogForSlotId("insert.image"))
        assertEquals(ActiveTabletDialog.TableProperties, DialogSlotRouter.dialogForSlotId("table.properties"))
        assertEquals(ActiveTabletDialog.TableFormula, DialogSlotRouter.dialogForSlotId("table.formula"))
        assertEquals(ActiveTabletDialog.TableSort, DialogSlotRouter.dialogForSlotId("table.sort"))
        assertEquals(ActiveTabletDialog.SplitCell, DialogSlotRouter.dialogForSlotId("table.splitCell"))
        assertEquals(
            ActiveTabletDialog.ConvertTextTable(tableToText = false),
            DialogSlotRouter.dialogForSlotId("table.convertTextToTable"),
        )
        assertEquals(
            ActiveTabletDialog.ConvertTextTable(tableToText = true),
            DialogSlotRouter.dialogForSlotId("table.convertTableToText"),
        )
        assertEquals(ActiveTabletDialog.ImageCrop, DialogSlotRouter.dialogForSlotId("image.crop"))
        assertEquals(ActiveTabletDialog.ImageResize, DialogSlotRouter.dialogForSlotId("image.resize"))
        assertEquals(ActiveTabletDialog.Hyperlink, DialogSlotRouter.dialogForSlotId("insert.hyperlink"))
        assertEquals(ActiveTabletDialog.Bookmark, DialogSlotRouter.dialogForSlotId("insert.bookmark"))
        assertEquals(ActiveTabletDialog.Equation, DialogSlotRouter.dialogForSlotId("insert.equation"))
        assertEquals(ActiveTabletDialog.InsertSymbol, DialogSlotRouter.dialogForSlotId("insert.symbol"))
        assertEquals(ActiveTabletDialog.Watermark, DialogSlotRouter.dialogForSlotId("insert.watermark"))

        assertEquals(ActiveTabletDialog.FindReplace(replaceMode = false), DialogSlotRouter.dialogForSlotId("edit.find"))
        assertEquals(ActiveTabletDialog.FindReplace(replaceMode = true), DialogSlotRouter.dialogForSlotId("edit.replace"))
        assertEquals(ActiveTabletDialog.GoTo, DialogSlotRouter.dialogForSlotId("edit.goTo"))
        assertEquals(ActiveTabletDialog.WordCount, DialogSlotRouter.dialogForSlotId("tools.wordCount"))
        assertEquals(ActiveTabletDialog.SpellingAndProofing, DialogSlotRouter.dialogForSlotId("tools.spelling"))
        assertEquals(ActiveTabletDialog.LanguageAndLocale, DialogSlotRouter.dialogForSlotId("tools.language"))
        assertEquals(ActiveTabletDialog.ComplianceCheck, DialogSlotRouter.dialogForSlotId("tools.compliance"))
        assertEquals(ActiveTabletDialog.CompareDocuments, DialogSlotRouter.dialogForSlotId("compare.documents"))
        assertEquals(ActiveTabletDialog.MasterDocumentWizard, DialogSlotRouter.dialogForSlotId("master.manage"))
        assertEquals(ActiveTabletDialog.RedactionAndPrivacy, DialogSlotRouter.dialogForSlotId("review.redact"))
        assertEquals(ActiveTabletDialog.ProtectDocument, DialogSlotRouter.dialogForSlotId("review.protectDocument"))
        assertEquals(ActiveTabletDialog.SaveNamedVersion, DialogSlotRouter.dialogForSlotId("version.save_named"))
        assertEquals(ActiveTabletDialog.DocumentProperties, DialogSlotRouter.dialogForSlotId("file.properties"))
        assertEquals(ActiveTabletDialog.Settings, DialogSlotRouter.dialogForSlotId("app.settings"))
        assertEquals(ActiveTabletDialog.About, DialogSlotRouter.dialogForSlotId("help.about"))

        assertNull(DialogSlotRouter.dialogForSlotId("text.bold"))
        assertNull(DialogSlotRouter.dialogForSlotId("unknown.slot"))
        assertNotNull(DialogSlotRouter.dialogForSlotId("  edit.find  "))
    }

    @Test
    fun wordCountMethodOptionResolvesAllMethodsAndDefaultsToUax29() {
        assertEquals(5, WordCountMethodOption.entries.size)
        assertEquals(WordCountMethodOption.UAX29, WordCountMethodOption.fromId(null))
        assertEquals(WordCountMethodOption.UAX29, WordCountMethodOption.fromId("unknown"))
        for (method in WordCountMethodOption.entries) {
            assertEquals(method, WordCountMethodOption.fromId(method.id))
            assertTrue(method.label.isNotBlank())
            assertTrue(method.description.isNotBlank())
        }
    }

    @Test
    fun packChecksumVerifierAcceptsMatchingSha256AndRejectsMismatch() {
        val payload = "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz\n".toByteArray(Charsets.UTF_8)
        val expectedHash = PackChecksumVerifier.sha256Hex(payload)
        assertEquals(64, expectedHash.length)

        val out = ByteArrayOutputStream()
        val copied = PackChecksumVerifier.copyBoundedAndVerifySha256(
            input = ByteArrayInputStream(payload),
            output = out,
            maxBytes = payload.size.toLong(),
            expectedSha256Hex = expectedHash.uppercase(),
        )
        assertEquals(payload.size.toLong(), copied)
        assertArrayEquals(payload, out.toByteArray())

        val badHash = "0".repeat(64)
        assertThrows(IOException::class.java) {
            PackChecksumVerifier.copyBoundedAndVerifySha256(
                input = ByteArrayInputStream(payload),
                output = ByteArrayOutputStream(),
                maxBytes = 1024L,
                expectedSha256Hex = badHash,
            )
        }
    }

    @Test
    fun packChecksumVerifierEnforcesSizeCapHttpsAndSafePathSegments() {
        val payload = ByteArray(256) { 0x41 }
        val hash = PackChecksumVerifier.sha256Hex(payload)

        assertThrows(IOException::class.java) {
            PackChecksumVerifier.copyBoundedAndVerifySha256(
                input = ByteArrayInputStream(payload),
                output = ByteArrayOutputStream(),
                maxBytes = 255L,
                expectedSha256Hex = hash,
            )
        }

        assertTrue(PackChecksumVerifier.isValidHttpsUrl("https://raw.githubusercontent.com/org/repo/main/de_DE.dic"))
        assertFalse(PackChecksumVerifier.isValidHttpsUrl("http://raw.githubusercontent.com/org/repo/main/de_DE.dic"))
        assertFalse(PackChecksumVerifier.isValidHttpsUrl("file:///etc/passwd"))
        assertFalse(PackChecksumVerifier.isValidHttpsUrl("   "))
        assertFalse(PackChecksumVerifier.isValidHttpsUrl("https:///missing-host"))

        assertEquals("dict-de-DE", PackChecksumVerifier.sanitizePackPathSegment("dict-de-DE"))
        assertThrows(IllegalArgumentException::class.java) {
            PackChecksumVerifier.sanitizePackPathSegment("../escape")
        }
        assertThrows(IllegalArgumentException::class.java) {
            PackChecksumVerifier.sanitizePackPathSegment("dir/file.dic")
        }
        assertThrows(IllegalArgumentException::class.java) {
            PackChecksumVerifier.sanitizePackPathSegment("   ")
        }
    }

    @Test
    fun a11yTreeParserFlattensHeadingsParagraphsAndNestedTableCells() {
        val sampleJson = """
            {
              "pageIndex": 0,
              "pageWidthPt": 612.0,
              "pageHeightPt": 792.0,
              "nodes": [
                {
                  "id": 1,
                  "role": "heading",
                  "level": 1,
                  "paragraphId": 10,
                  "text": "Quarterly Report",
                  "boundsPt": { "leftPt": 72.0, "topPt": 72.0, "widthPt": 468.0, "heightPt": 24.0 },
                  "children": []
                },
                {
                  "id": 2,
                  "role": "paragraph",
                  "paragraphId": 11,
                  "text": "See details online.",
                  "boundsPt": { "left": 72.0, "top": 104.0, "right": 300.0, "bottom": 120.0 },
                  "children": [
                    {
                      "id": 3,
                      "role": "link",
                      "text": "online",
                      "boundsPt": { "leftPt": 150.0, "topPt": 104.0, "widthPt": 40.0, "heightPt": 14.0 },
                      "children": []
                    }
                  ]
                },
                {
                  "id": 4,
                  "role": "table",
                  "rowCount": 1,
                  "colCount": 2,
                  "boundsPt": { "leftPt": 72.0, "topPt": 140.0, "widthPt": 468.0, "heightPt": 40.0 },
                  "children": [
                    {
                      "id": 5,
                      "role": "row",
                      "rowIndex": 0,
                      "boundsPt": { "leftPt": 72.0, "topPt": 140.0, "widthPt": 468.0, "heightPt": 40.0 },
                      "children": [
                        {
                          "id": 6,
                          "role": "cell",
                          "rowIndex": 0,
                          "colIndex": 0,
                          "boundsPt": { "leftPt": 72.0, "topPt": 140.0, "widthPt": 234.0, "heightPt": 40.0 },
                          "children": [
                            {
                              "id": 7,
                              "role": "paragraph",
                              "paragraphId": 12,
                              "text": "Revenue",
                              "boundsPt": { "leftPt": 76.0, "topPt": 144.0, "widthPt": 100.0, "heightPt": 16.0 },
                              "children": []
                            }
                          ]
                        },
                        {
                          "id": 8,
                          "role": "cell",
                          "rowIndex": 0,
                          "colIndex": 1,
                          "boundsPt": { "leftPt": 306.0, "topPt": 140.0, "widthPt": 234.0, "heightPt": 40.0 },
                          "children": [
                            {
                              "id": 9,
                              "role": "paragraph",
                              "paragraphId": 13,
                              "text": "$42M",
                              "boundsPt": { "leftPt": 310.0, "topPt": 144.0, "widthPt": 60.0, "heightPt": 16.0 },
                              "children": []
                            }
                          ]
                        }
                      ]
                    }
                  ]
                }
              ]
            }
        """.trimIndent()

        val tree = A11yTreeParser.parse(sampleJson)
        assertEquals(0, tree.pageIndex)
        assertEquals(612f, tree.pageWidthPt, 0.01f)
        assertEquals(792f, tree.pageHeightPt, 0.01f)

        // Heading + Paragraph + Link + Table + Cell0 + Para(Revenue) + Cell1 + Para($42M) = 8 nodes
        assertEquals(8, tree.nodes.size)
        val heading = tree.nodes[0]
        assertEquals("heading", heading.role)
        assertEquals(1, heading.level)
        assertEquals("Quarterly Report", heading.text)
        assertEquals(540f, heading.rightPt, 0.01f)
        assertEquals(96f, heading.bottomPt, 0.01f)

        val para = tree.nodes[1]
        assertEquals("paragraph", para.role)
        assertEquals(300f, para.rightPt, 0.01f)
        assertEquals(120f, para.bottomPt, 0.01f)

        val link = tree.nodes[2]
        assertEquals("link", link.role)
        assertEquals("online", link.text)

        val table = tree.nodes[3]
        assertEquals("table", table.role)
        assertEquals("Table 1 by 2", table.text)

        val cell0 = tree.nodes[4]
        assertEquals("cell", cell0.role)
        assertEquals("Row 1, Column 1", cell0.text)

        val cellPara1 = tree.nodes[7]
        assertEquals("paragraph", cellPara1.role)
        assertEquals("$42M", cellPara1.text)

        val pxBounds = A11yTreeParser.ptBoundsToViewRect(
            node = heading,
            scaleX = 2f,
            scaleY = 2f,
            offsetXPx = 10f,
            offsetYPx = 20f,
        )
        assertEquals(154, pxBounds.left)
        assertEquals(164, pxBounds.top)
        assertEquals(1090, pxBounds.right)
        assertEquals(212, pxBounds.bottom)
        assertTrue(pxBounds.contains(200f, 180f))
        assertFalse(pxBounds.contains(10f, 10f))

        val emptyTree = A11yTreeParser.parse("   ")
        assertTrue(emptyTree.nodes.isEmpty())
    }

    @Test
    fun autoRecoverCoordinatorValidatesIdsResolvesDirectoryAndFormatsTimestamps() {
        assertTrue(AutoRecoverCoordinator.isValidDocumentId("doc_123-ABC"))
        assertFalse(AutoRecoverCoordinator.isValidDocumentId("../bad"))
        assertFalse(AutoRecoverCoordinator.isValidDocumentId(""))
        assertFalse(AutoRecoverCoordinator.isValidDocumentId("a".repeat(65)))

        assertEquals("doc_1", AutoRecoverCoordinator.validateDocumentId("  doc_1  "))
        assertThrows(IllegalArgumentException::class.java) {
            AutoRecoverCoordinator.validateDocumentId("../escape")
        }
        assertThrows(IllegalArgumentException::class.java) {
            AutoRecoverCoordinator.validateRecoveryDir("   ")
        }

        val tempRoot = Files.createTempDirectory("rocx-recover-test").toFile()
        try {
            val resolved = AutoRecoverCoordinator.resolveRecoveryDir(tempRoot, ensureCreated = true)
            assertTrue(resolved.exists() && resolved.isDirectory)
            assertEquals("recovery", resolved.name)
        } finally {
            tempRoot.deleteRecursively()
        }

        assertEquals("Unknown", AutoRecoverCoordinator.formatSavedTimestamp(0UL, ZoneId.of("UTC")))
        assertEquals(
            "2026-01-15 12:30",
            AutoRecoverCoordinator.formatSavedTimestamp(1768480200UL, ZoneId.of("UTC")),
        )
    }

    @Test
    fun localeSyncHelperMapsRtlDirectionAndLanguageTags() {
        assertEquals(LayoutDirection.Rtl, LocaleSyncHelper.layoutDirectionForRtl(true))
        assertEquals(LayoutDirection.Ltr, LocaleSyncHelper.layoutDirectionForRtl(false))

        assertTrue(LocaleSyncHelper.isRtlLanguageTag("ar-EG"))
        assertTrue(LocaleSyncHelper.isRtlLanguageTag("he-IL"))
        assertTrue(LocaleSyncHelper.isRtlLanguageTag("fa"))
        assertFalse(LocaleSyncHelper.isRtlLanguageTag("en-US"))
        assertFalse(LocaleSyncHelper.isRtlLanguageTag("de-DE"))

        assertEquals("pt-BR", LocaleSyncHelper.normalizeLanguageTag("  pt_BR  "))
        assertThrows(IllegalArgumentException::class.java) {
            LocaleSyncHelper.normalizeLanguageTag("   ")
        }
    }
}
