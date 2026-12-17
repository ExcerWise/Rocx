# Rocx errors and notifications in English

Use Find to search for a phrase. Identical messages share a row. Translation keys refer to crates/rocx-i18n/locales/en.json and crates/rocx-i18n/desktop/en.json. Other references give the source file and line.

Braces and dollar signs mark runtime values such as filenames, counts and error details. A literal \n marks a line break.

This source inventory includes alerts, validation feedback, disabled-action explanations, status updates, confirmations and accessibility announcements. Availability depends on platform, edition and document state. Static extraction can miss assembled strings or include messages that never reach the interface. External errors and document-provided text vary at runtime.

- [Editor and document messages](#editor-and-document-messages) (302)
- [Dialog messages](#dialog-messages) (106)
- [Unavailable actions](#unavailable-actions) (78)
- [Desktop and startup](#desktop-and-startup) (116)
- [Android](#android) (97)
- [Command line](#command-line) (26)
- [Installer](#installer) (15)
- [Proofreading](#proofreading) (23)
- [Document structure](#document-structure) (38)
- [Import and export](#import-and-export) (24)
- [Safe loading](#safe-loading) (13)
- [Additional diagnostics](#additional-diagnostics) (373)

## Editor and document messages

| English message | Translation key or source |
| --- | --- |
| <code>"{name}" could not be opened because the sandboxed loader is unavailable ({detail}).</code> | <code>banners.sandboxLoadUnavailable</code> |
| <code>"{name}" could not be opened because the sandboxed loader terminated unexpectedly ({detail}).</code> | <code>banners.sandboxLoadCrashed</code> |
| <code>"{name}" exceeded the sandbox memory limit ({detail}).</code> | <code>banners.sandboxLoadMemory</code> |
| <code>"{name}" timed out while loading in the sandbox ({detail}).</code> | <code>banners.sandboxLoadTimeout</code> |
| <code>"{name}" was imported from a lossy format. Use Save As to write a .docx copy without overwriting the source.</code> | <code>banners.lossyImport</code> |
| <code>A chart keeps at least one series and one category, and up to 255 series and 4,000 categories.</code> | <code>chart.data.fieldErrors.limit</code> |
| <code>A chart needs at least one series and one category.</code> | <code>chart.errors.empty</code> |
| <code>A content control locks this text, so this decision would change locked content. Ask the document owner to remove the lock.</code> | <code>review.refusedLockedContent</code> |
| <code>A document holds tracked changes that cannot be accepted. Accept or reject them in that document, then compare again.</code> | <code>compareDocuments.reasons.unresolvedRevisions</code> |
| <code>A name or label has characters that a chart cannot keep.</code> | <code>chart.errors.invalidText</code> |
| <code>A new version of Rocx ({version}) is available. You are currently running {current}. Would you like to download and install it?</code> | <code>update.availablePrompt</code> |
| <code>A style cannot be based on itself or create a circular inheritance loop.</code> | <code>stylesDialog.basedOnCycle</code> |
| <code>A valid date is required. The field will be cleared.</code> | <code>textFormField.invalidDate</code> |
| <code>A valid number is required. The field will be cleared.</code> | <code>textFormField.invalidNumber</code> |
| <code>Added "{word}" to custom dictionary.</code> | <code>proofing.customWordSaved</code> |
| <code>After saving, the open document will update to match the saved Markdown file. Choose "Save as .docx…" to keep all formatting.</code> | <code>markdownSave.continueNote</code> |
| <code>After saving, the open document will update to match the saved OpenDocument Text file. Choose "Save as .docx…" to keep all formatting.</code> | <code>odtSave.continueNote</code> |
| <code>All text uses the main language ({main}).</code> | <code>languagesOverview.noForeignSpans</code> |
| <code>An error occurred while rendering this component. Please try again or contact support if the problem persists.</code> | <code>errors.errorDescription</code> |
| <code>An unsaved AutoRecover draft is available.</code> | <code>recovery.backupAvailable</code> |
| <code>Another compare, a preview, or a document refresh is running. Try again when it ends.</code> | <code>compareDocuments.errors.busy</code> |
| <code>Apply Language &amp; Switch Template</code> | <code>proofing.switchTemplateYes</code> |
| <code>Attached template "{target}" blocked: {reason}</code> | <code>banners.templateBlocked</code> |
| <code>Attached template "{target}" lies outside your trusted templates folder. Update document styles?</code> | <code>banners.templateConsent</code> |
| <code>Attached template was blocked for security reasons ({reason}).</code> | <code>templates.blockedWarning</code> |
| <code>blocked by sandbox policy</code> | <code>canvas.dropReasonSandbox</code> |
| <code>Blocked unsafe link scheme. Only http://, https://, mailto:, and #bookmark links are allowed.</code> | <code>hyperlink.unsafeScheme</code> |
| <code>Cannot drop "{name}": {reason}</code> | <code>canvas.dropRejectedSingle</code> |
| <code>Cannot insert dropped images in read-only mode</code> | <code>canvas.dropImageReadOnly</code> |
| <code>Cannot insert the picture</code> | <code>imageInsert.errors.title</code> |
| <code>Catching up with the latest changes…</code> | <code>collaboration.status.syncing</code> |
| <code>Charts cannot change while you suggest edits. Switch to Editing to change this chart.</code> | <code>chart.errors.suggesting</code> |
| <code>Check the default value, type, format, and maximum length.</code> | <code>textFormField.invalidOptions</code> |
| <code>Checking GitHub Releases for updates…</code> | <code>update.checking</code> |
| <code>Checks locale-specific spacing around guillemets and punctuation.</code> | <code>proofing.rules.grammarMultilingualPunctuation.desc</code> |
| <code>Checks spacing before and after punctuation marks.</code> | <code>proofing.rules.stylePunctuationSpacing.desc</code> |
| <code>Checks whether sentences begin with a capital letter.</code> | <code>proofing.rules.grammarSentenceCapitalization.desc</code> |
| <code>Choose a document to compare with first.</code> | <code>compareDocuments.fileRequired</code> |
| <code>Choose another version of this document. Its differences appear here as tracked changes.</code> | <code>compareDocuments.description</code> |
| <code>Comments and tracked revision history</code> | <code>exportLoss.loss.commentsAndRevisions</code> |
| <code>Comments, tracked changes, and bookmarks</code> | <code>markdownSave.loss.reviewAndAnnotations</code> |
| <code>Compare documents is not available for this document.</code> | <code>compareDocuments.errors.unavailable</code> |
| <code>Compare footnotes and endnotes</code> | <code>compare.compareNotes</code> |
| <code>Compare headers and footers</code> | <code>compare.compareHeadersFooters</code> |
| <code>Complex fields, line numbering, page borders, and vertical text flow</code> | <code>odtSave.loss.advancedSectionAndFieldFeatures</code> |
| <code>Complex script (RTL) language</code> | <code>proofing.languageBidi</code> |
| <code>Component Stack:</code> | <code>errors.componentStack</code> |
| <code>Connecting to the document…</code> | <code>collaboration.status.connecting</code> |
| <code>Content control and contents locked</code> | <code>contentControl.lock.sdtContentLocked</code> |
| <code>Content control locked</code> | <code>contentControl.lock.sdtLocked</code> |
| <code>Content controls and legacy form fields</code> | <code>odtSave.loss.contentControlsAndForms</code> |
| <code>Content controls, form fields, and dynamic fields</code> | <code>exportLoss.loss.contentControlsAndFields</code> |
| <code>Content editing is locked on this control.</code> | <code>contentControl.inspectorPanel.lockedNote</code> |
| <code>Contents locked</code> | <code>contentControl.lock.contentLocked</code> |
| <code>Could not add the comment.</code> | <code>review.commentRefused</code> |
| <code>Could not check for updates: {reason}</code> | <code>update.checkError</code> |
| <code>Could not compare the documents.</code> | <code>compareDocuments.errors.failed</code> |
| <code>Could not download update: {reason}</code> | <code>update.downloadError</code> |
| <code>Could not make this change.</code> | <code>review.actionRefused</code> |
| <code>Could not open logs folder: {detail}</code> | <code>about.openLogsError</code> |
| <code>Could not post the reply.</code> | <code>review.replyRefused</code> |
| <code>Could not read the chosen file.</code> | <code>compareDocuments.readFailed</code> |
| <code>Could not save this comment. Your draft is kept.</code> | <code>comments.editRefused</code> |
| <code>Could not start installer: {reason}</code> | <code>update.launchError</code> |
| <code>Crop values must be percentages from 0 to 100.</code> | <code>imageProperties.errors.invalidCrop</code> |
| <code>Current version: {version}</code> | <code>update.currentVersion</code> |
| <code>Custom styles and style definitions</code> | <code>markdownSave.loss.customStyles</code> |
| <code>Detects commonly confused word pairs in clear context.</code> | <code>proofing.rules.grammarConfusedWords.desc</code> |
| <code>Detects frequent subject-verb agreement mistakes.</code> | <code>proofing.rules.grammarSubjectVerbCommon.desc</code> |
| <code>Do not check spelling or grammar</code> | <code>proofing.doNotCheck</code> |
| <code>Do you annotate with shapes, embedded media, or image effects?</code> | <code>features.group.shapesAndObjects.question</code> |
| <code>Do you build interactive forms or send mail-merge batches?</code> | <code>features.group.forms.question</code> |
| <code>Do you collaborate using Track Changes, comments, or document comparison?</code> | <code>features.group.reviewing.question</code> |
| <code>Do you design multi-column newsletters, magazines, or custom page grids?</code> | <code>features.group.desktopPublishing.question</code> |
| <code>Do you export to EPUB, Markdown, OpenDocument, or batch folders?</code> | <code>features.group.multiFormatExport.question</code> |
| <code>Do you insert diagrams, QR codes, or barcodes?</code> | <code>features.group.smartGraphics.question</code> |
| <code>Do you inspect metadata, redact sensitive text, or lock documents?</code> | <code>features.group.securityPrivacy.question</code> |
| <code>Do you manage custom style sets and reusable templates?</code> | <code>features.group.stylesAndTemplates.question</code> |
| <code>Do you style pages with watermarks, borders, or backgrounds?</code> | <code>features.group.designAndBackground.question</code> |
| <code>Do you work with data-heavy tables, formulas, or sorting?</code> | <code>features.group.advancedTables.question</code> |
| <code>Do you write academic papers with citations, footnotes, or an index?</code> | <code>features.group.scientific.question</code> |
| <code>Do you write books, manuals, or multi-part reports?</code> | <code>features.group.largeDocuments.question</code> |
| <code>Do you write in multiple languages or right-to-left scripts?</code> | <code>features.group.multiLanguage.question</code> |
| <code>Do you write mathematical formulas or scientific equations?</code> | <code>features.group.math.question</code> |
| <code>Document layout unavailable</code> | <code>desktop.layoutUnavailable</code> |
| <code>Document protection restrictions and attached template links</code> | <code>odtSave.loss.documentProtectionAndTemplates</code> |
| <code>Downloading {file} ({downloaded} / {total})…</code> | <code>update.downloading</code> |
| <code>Downloading {file} ({downloaded})…</code> | <code>update.downloadingUnknownSize</code> |
| <code>Drop a PNG, JPEG, GIF, or text.</code> | <code>drop.errors.unsupported</code> |
| <code>Drop onto editable text.</code> | <code>drop.errors.noTarget</code> |
| <code>Each value must be a number.</code> | <code>chart.errors.notNumber</code> |
| <code>Embedded OLE objects, ActiveX controls, and VBA macros</code> | <code>exportLoss.loss.embeddedObjectsAndMacros</code><br><code>odtSave.loss.embeddedObjectsAndMacros</code> |
| <code>Enter a number for each X value.</code> | <code>chart.data.fieldErrors.xNumber</code> |
| <code>Enter a number, or leave the cell empty.</code> | <code>chart.data.fieldErrors.number</code> |
| <code>Enter a valid field value before leaving this field.</code> | <code>textFormField.invalidValue</code> |
| <code>Enter a version name of 1 to 256 bytes without control characters.</code> | <code>versionHistory.labelInvalid</code> |
| <code>Enter positive width and height values.</code> | <code>imageProperties.errors.invalidDimensions</code> |
| <code>Enter valid horizontal and vertical position values.</code> | <code>imageProperties.errors.invalidPosition</code> |
| <code>Equations, drawings, text boxes, and content controls</code> | <code>markdownSave.loss.richObjects</code> |
| <code>Error code: {code}</code> | <code>openFailure.code</code> |
| <code>Error:</code> | <code>errors.errorLabel</code> |
| <code>exceeds 32 MiB size limit</code> | <code>canvas.dropReasonTooLarge</code> |
| <code>Export Compatibility Warning</code> | <code>exportLoss.title</code> |
| <code>Export failed: {message}</code> | <code>toolbar.exportFailed</code> |
| <code>External local template requires your explicit confirmation before updating styles.</code> | <code>templates.requiresConfirmation</code> |
| <code>file could not be read</code> | <code>canvas.dropReasonIo</code> |
| <code>Flags consecutive duplicated words such as 'the the'.</code> | <code>proofing.rules.grammarRepeatedWord.desc</code> |
| <code>Flags consecutive spaces between words.</code> | <code>proofing.rules.styleDoubleSpace.desc</code> |
| <code>Flags mismatched English indefinite articles ('a' vs 'an').</code> | <code>proofing.rules.grammarArticleAn.desc</code> |
| <code>Flags repeated punctuation marks such as ',,' or '!!'.</code> | <code>proofing.rules.styleRepeatedPunctuation.desc</code> |
| <code>Flags unexpected internal uppercase letters inside words.</code> | <code>proofing.rules.grammarMixedCaseWord.desc</code> |
| <code>Flags unmatched parentheses, brackets, or braces in a paragraph.</code> | <code>proofing.rules.grammarUnpairedBrackets.desc</code> |
| <code>Flat OpenDocument Text (.fodt)</code> | <code>exportLoss.format.fodt</code> |
| <code>Floating drawings, shapes, charts, and SmartArt</code> | <code>exportLoss.loss.drawingsAndShapes</code> |
| <code>Font families and font sizes</code> | <code>markdownSave.loss.fontsAndSizes</code> |
| <code>Form validation: {count} error(s) — {first}</code> | <code>forms.validateErrors</code> |
| <code>Headers, footers, page borders, and section layout</code> | <code>exportLoss.loss.headersFootersAndSections</code> |
| <code>Highlights passive voice constructions for clearer phrasing.</code> | <code>proofing.rules.stylePassiveVoice.desc</code> |
| <code>Image content does not match its type</code> | <code>image.contentMismatch</code> |
| <code>Image could not be decoded</code> | <code>image.decodeFailed</code> |
| <code>Image exceeds size limits</code> | <code>image.resourceLimit</code> |
| <code>Image missing</code> | <code>image.missingResource</code> |
| <code>Import notice: {message}</code> | <code>banners.importWarningSingle</code> |
| <code>Import notices ({count}): {message}</code> | <code>banners.importWarningMultiple</code> |
| <code>Imported {count} style(s) from template.</code> | <code>stylesDialog.importSuccess</code> |
| <code>Invalid field value</code> | <code>textFormField.invalidTitle</code> |
| <code>Invalid image</code> | <code>image.invalidResource</code> |
| <code>Invalid search expression</code> | <code>documentLibrary.invalidExpression</code> |
| <code>Last saved {time}</code> | <code>recovery.modifiedAt</code> |
| <code>Link copied to clipboard</code> | <code>editor.linkCopied</code> |
| <code>Loading</code> | <code>loading.label</code> |
| <code>Markdown export failed</code> | <code>toolbar.exportMarkdownFailed</code> |
| <code>New version: {version}</code> | <code>update.newVersion</code> |
| <code>No automatic installer package was found for this platform. You can download it from the GitHub Releases page.</code> | <code>update.noAssetNotice</code> |
| <code>No bookmark is named “{name}”.</code> | <code>navigation.goTo.notFound</code> |
| <code>No bookmarks match.</code> | <code>navigation.goTo.noMatches</code> |
| <code>No changes or comments</code> | <code>review.empty</code> |
| <code>No chart selected</code> | <code>chart.pane.emptyTitle</code> |
| <code>No compliance violations found.</code> | <code>compliance.noViolations</code> |
| <code>No documents match your search.</code> | <code>documentLibrary.noMatches</code> |
| <code>No headings found. Add headings to your document to see them here.</code> | <code>documentOutline.noHeadings</code><br><code>navigation.headings.noHeadings</code> |
| <code>No list items configured.</code> | <code>formPicker.noItems</code> |
| <code>No objects found in this document.</code> | <code>navigator.empty</code> |
| <code>No preview available.</code> | <code>print.noPreview</code> |
| <code>No protection (Editable)</code> | <code>protectDocument.none</code> |
| <code>No recent documents match your search.</code> | <code>startScreen.emptyRecent</code> |
| <code>No recovery drafts available.</code> | <code>recovery.noDrafts</code> |
| <code>No results</code> | <code>navigation.find.noResults</code> |
| <code>No saved versions yet.</code> | <code>versionHistory.empty</code> |
| <code>No shape selected</code> | <code>shape.pane.emptyTitle</code> |
| <code>No supported documents found in this folder.</code> | <code>documentLibrary.emptyFolder</code> |
| <code>No system fonts found.</code> | <code>fontViewer.noFonts</code> |
| <code>No templates match your search.</code> | <code>startScreen.emptyTemplates</code> |
| <code>not a regular file</code> | <code>canvas.dropReasonNotFile</code> |
| <code>Not available in this preview build</code> | <code>formattingBar.unavailableInPreview</code> |
| <code>Offline. Editing resumes when the connection returns.</code> | <code>collaboration.status.offlinePaused</code> |
| <code>Offline. You can keep editing; your changes sync when the connection returns.</code> | <code>collaboration.status.offline</code> |
| <code>Package: {file} ({size})</code> | <code>update.installerInfo</code> |
| <code>Page setup, margins, columns, headers, footers, and watermarks</code> | <code>markdownSave.loss.pageLayoutAndHeaders</code> |
| <code>Paragraph alignment, indentation, spacing, borders, and tab stops</code> | <code>markdownSave.loss.paragraphFormatting</code> |
| <code>PDF export failed</code> | <code>toolbar.exportPdfFailed</code> |
| <code>Pick a dash type from the list.</code> | <code>shape.pane.errors.dash</code> |
| <code>Pick a fill color first.</code> | <code>shape.pane.errors.noSolidFill</code> |
| <code>Place cursor inside a table.</code> | <code>tableSidebar.noTableSelected</code> |
| <code>Position is available only for floating images.</code> | <code>imageProperties.positionUnavailable</code> |
| <code>Print failed</code> | <code>toolbar.printFailed</code> |
| <code>Printing failed: {message}</code> | <code>toolbar.printFailedMessage</code> |
| <code>Read-only view: drop a document to open it</code> | <code>canvas.dropFilesReadOnly</code> |
| <code>Read-only, no edits</code> | <code>editingMode.viewingHint</code> |
| <code>Recovered an earlier verified snapshot because the newest snapshot was unreadable.</code> | <code>recovery.fallbackNotice</code> |
| <code>Replaced occurrence.</code> | <code>findReplace.replacedOne</code> |
| <code>Replaced {count} occurrence(s).</code> | <code>findReplace.replacedAll</code> |
| <code>Require all edits to be recorded as tracked changes without accepting or rejecting.</code> | <code>protectDocument.trackedChangesDesc</code> |
| <code>Restore a recovered document to inspect or save it, or discard unwanted drafts.</code> | <code>recovery.chooseDraftHint</code> |
| <code>Restore Recovered Document</code> | <code>recovery.restoreDraft</code> |
| <code>Rich character, paragraph, and table formatting</code> | <code>exportLoss.loss.stylesAndFormatting</code> |
| <code>Rocx {version} is up to date.</code> | <code>update.upToDate</code> |
| <code>Save changes to "{name}" before continuing?</code> | <code>savePrompt.body</code> |
| <code>Saved as Markdown. Unsupported styles and formatting were removed.</code> | <code>markdownSave.savedStrippedBanner</code> |
| <code>Saved as OpenDocument Text. Unsupported features were removed or simplified.</code> | <code>odtSave.savedStrippedBanner</code> |
| <code>Saving "{name}" as Markdown will strip styles and formatting that Markdown does not support:</code> | <code>markdownSave.body</code> |
| <code>Saving "{name}" as OpenDocument Text will remove or degrade features that ODF does not support:</code> | <code>odtSave.body</code> |
| <code>Saving "{name}" as {format} will remove or simplify features not supported by that format:</code> | <code>exportLoss.body</code> |
| <code>Select a non-empty text span inside one paragraph before changing proofing language.</code> | <code>proofing.selectTextForLanguage</code> |
| <code>Select one chart.</code> | <code>chart.errors.noChart</code> |
| <code>Select one shape, text box, or line.</code> | <code>shape.errors.noShape</code> |
| <code>Sent PDF print job ({path}) to system spooler.</code> | <code>print.submitted</code> |
| <code>Sheet {current} of {total}</code> | <code>print.previewSheet</code> |
| <code>Something went wrong</code> | <code>errors.somethingWentWrong</code> |
| <code>Something went wrong while opening this file. Try again. If the problem continues, try another copy of the file.</code> | <code>openFailure.reasons.unknown</code> |
| <code>Spelling check is complete. No misspellings found.</code> | <code>proofing.noIssues</code> |
| <code>Suggests concise alternatives to verbose phrases.</code> | <code>proofing.rules.styleWordiness.desc</code> |
| <code>Suggests typographic em-dashes and balanced quotation marks.</code> | <code>proofing.rules.styleTypographyQuotesDashes.desc</code> |
| <code>Switch the document's linked template to "{template}" and apply its language defaults and page size?</code> | <code>proofing.switchTemplatePromptBody</code> |
| <code>Table borders, cell shading, column widths, and merged cells</code> | <code>markdownSave.loss.tableFormatting</code> |
| <code>Text colors, text highlighting, and background shading</code> | <code>markdownSave.loss.colorsAndHighlighting</code> |
| <code>That equation could not be applied. Check the syntax and try again.</code> | <code>equationPopup.refused</code> |
| <code>That link could not be applied. Check the address and try again.</code> | <code>hyperlinkPopup.refused</code> |
| <code>The bookmark could not be shown.</code> | <code>navigation.goTo.failed</code> |
| <code>The cell references of the chart do not form one table, so you can change only names and values.</code> | <code>chart.errors.layout</code> |
| <code>The chart already has this type.</code> | <code>chart.errors.sameType</code> |
| <code>The chart cannot use this value.</code> | <code>chart.errors.invalidValue</code> |
| <code>The chart combines more than one chart type.</code> | <code>chart.errors.combination</code> |
| <code>The chart has categories in more than one level.</code> | <code>chart.errors.multiLevel</code> |
| <code>The chart has more data than the editor edits.</code> | <code>chart.errors.tooLarge</code> |
| <code>The chart has no data series.</code> | <code>chart.errors.noData</code> |
| <code>The chart hides some of its series.</code> | <code>chart.errors.filtered</code> |
| <code>The chosen file is empty.</code> | <code>compareDocuments.errors.empty</code> |
| <code>The chosen file is not a document that can be compared.</code> | <code>compareDocuments.errors.invalidRevised</code> |
| <code>The compare options are not valid.</code> | <code>compareDocuments.errors.invalidOptions</code> |
| <code>The compare result would not reproduce both documents, so it was not applied.</code> | <code>compareDocuments.reasons.unverified</code> |
| <code>The compare updated the document without tracked changes.</code> | <code>compareDocuments.recordedNoRevisions</code> |
| <code>The compare was canceled.</code> | <code>compareDocuments.errors.closed</code> |
| <code>The document changed while it was compared. Compare again.</code> | <code>compareDocuments.errors.documentChanged</code> |
| <code>The document is open for viewing only.</code> | <code>compareDocuments.errors.viewing</code> |
| <code>The document or drop position changed. Drop the image again.</code> | <code>imageInsert.errors.staleTarget</code> |
| <code>The documents are identical.</code> | <code>compare.identicalDocuments</code> |
| <code>The documents are too large to compare.</code> | <code>compareDocuments.errors.tooLarge</code> |
| <code>The documents differ in a header or footer of an earlier section, and that section has no matching section in the other document.</code> | <code>compareDocuments.reasons.headerFooter</code> |
| <code>The documents differ in content that cannot be shown as tracked changes, such as an embedded file.</code> | <code>compareDocuments.reasons.untrackedContent</code> |
| <code>The documents differ in content that cannot be shown as tracked changes.</code> | <code>compareDocuments.errors.unsupportedContent</code> |
| <code>The documents differ inside a content control that is locked or linked to data, so the changes there cannot be reviewed. Remove the lock or the link, then compare again.</code> | <code>compareDocuments.reasons.lockedContent</code> |
| <code>The documents have no differences.</code> | <code>compareDocuments.noDifferences</code> |
| <code>The editor cannot make this decision on this change. Keep the change, or edit the content with change tracking off.</code> | <code>review.refusedUnsupported</code> |
| <code>The editor does not edit the data of this chart type.</code> | <code>chart.errors.unsupportedType</code> |
| <code>The editor does not support this chart change.</code> | <code>chart.errors.unsupported</code> |
| <code>The embedded workbook cannot take this change. Give each series a different name, and keep the cells beside the data empty.</code> | <code>chart.errors.workbook</code> |
| <code>The file could not be read. It may be damaged, or it may be another type of file. Open it in a desktop word processor, save it as .docx, and then try again.</code> | <code>openFailure.reasons.damaged</code> |
| <code>The file is not a supported PNG, JPEG, or GIF image.</code> | <code>imageInsert.errors.invalidSignature</code> |
| <code>The image could not be inserted.</code> | <code>imageInsert.errors.refused</code> |
| <code>The image exceeds the maximum allowed size.</code> | <code>imageInsert.errors.oversize</code> |
| <code>The latest changes have not arrived. Rejoin to load the shared document.</code> | <code>collaboration.status.stalled</code> |
| <code>The open document cannot be read for a compare.</code> | <code>compareDocuments.errors.invalidOriginal</code> |
| <code>The open document cannot hold the result of this compare.</code> | <code>compareDocuments.reasons.packageStructure</code> |
| <code>The open document has tracked changes. The compare treats them as accepted.</code> | <code>compareDocuments.trackedChangesAccepted</code> |
| <code>The other version adds section or table settings that could not be undone by rejecting changes.</code> | <code>compareDocuments.reasons.unrecordedSettings</code> |
| <code>The PDF did not load for printing. Select Open PDF, then print from the PDF viewer.</code> | <code>toolbar.printLoadFailed</code> |
| <code>The selected file is empty.</code> | <code>imageInsert.errors.emptyFile</code> |
| <code>The selection changed. Select the shape again.</code> | <code>shape.errors.staleSelection</code> |
| <code>The series of the chart use different categories.</code> | <code>chart.errors.mixedCategories</code> |
| <code>The shape has no solid fill. Pick a fill color first.</code> | <code>shape.errors.noSolidFill</code> |
| <code>The shapes in this group have different fills. Pick a color to set them all.</code> | <code>shape.errors.mixedFill</code> |
| <code>The text in this box cannot be edited</code> | <code>imageOverlay.textLocked</code> |
| <code>The value is out of range.</code> | <code>shape.errors.outOfRange</code> |
| <code>These properties could not be applied.</code> | <code>imageProperties.errors.refused</code> |
| <code>This app and the shared document use different collaboration versions. Save a copy and contact your administrator.</code> | <code>collaboration.status.upgradeRequired</code> |
| <code>This box cannot be moved or resized</code> | <code>imageOverlay.locked</code> |
| <code>This browser cannot print PDF files from the page. Select Open PDF, then print from the PDF viewer.</code> | <code>toolbar.printNoViewer</code> |
| <code>This change is in a content control bound to external data, so it cannot be accepted or rejected here. Ask the document owner to update the linked data.</code> | <code>review.refusedBoundContent</code> |
| <code>This chart cannot be edited</code> | <code>chart.pane.notEditableTitle</code> |
| <code>This chart type does not keep the colors or axis titles that you set. Undo brings them back.</code> | <code>chart.format.typeChangeRemoved</code> |
| <code>This chart type has no axes.</code> | <code>chart.errors.noAxes</code> |
| <code>This comment is no longer available here. Your unsaved draft is kept so you can copy it.</code> | <code>comments.deletedDraft</code> |
| <code>This copy is out of sync with the shared document.</code> | <code>collaboration.status.outOfSync</code> |
| <code>This document has no building blocks for this gallery.</code> | <code>contentControl.gallery.empty</code> |
| <code>This document is protected against edits.</code> | <code>compareDocuments.errors.protected</code> |
| <code>This document is read-only.</code> | <code>drop.errors.readOnly</code> |
| <code>This drawing cannot be moved.</code> | <code>imageProperties.positionLocked</code> |
| <code>This field cannot be changed.</code> | <code>textFormField.unavailable</code> |
| <code>This file contains content that the editor does not open, for security reasons. Save it again as .docx in a desktop word processor, and then try again.</code> | <code>openFailure.reasons.blocked</code> |
| <code>This file did not open</code> | <code>openFailure.title</code> |
| <code>This file is not a .docx document. Choose a .docx file, or save this file as .docx in a desktop word processor and then try again.</code> | <code>openFailure.reasons.notDocx</code> |
| <code>This file is too large or too complex to open here. Try a smaller copy, for example one with fewer pages or images.</code> | <code>openFailure.reasons.tooLarge</code> |
| <code>This folder could not be read or is outside the allowed sandbox.</code> | <code>documentLibrary.folderUnavailable</code> |
| <code>This image format is not supported for insertion.</code> | <code>imageInsert.errors.unsupportedFormat</code> |
| <code>This older shape type has no transparency setting.</code> | <code>shape.errors.legacyTransparency</code> |
| <code>This part of the document is protected. Ask the document owner to remove the protection.</code> | <code>review.refusedProtected</code> |
| <code>This shared document cannot continue. Save a copy and share it again.</code> | <code>collaboration.status.newRoomRequired</code> |
| <code>Tracked changes are active in this document; content renders as final markup.</code> | <code>banners.trackedChangesActive</code> |
| <code>Tracked document moves and table, row, cell, section, or paragraph-mark property revisions</code> | <code>odtSave.loss.advancedReviewAndTracking</code> |
| <code>Type a color as #RRGGBB or as a color name.</code> | <code>shape.pane.errors.color</code> |
| <code>Type a color as #RRGGBB.</code> | <code>colorPicker.invalidHex</code> |
| <code>Type a number from 0 to 100.</code> | <code>shape.pane.errors.transparency</code> |
| <code>Type a width from 0.25 to 1584 points.</code> | <code>shape.pane.errors.width</code> |
| <code>Unable to Parse Document</code> | <code>errors.unableToParse</code> |
| <code>Underline, subscript, superscript, and advanced character formatting</code> | <code>markdownSave.loss.characterFormatting</code> |
| <code>Unsaved Changes</code> | <code>savePrompt.title</code><br><code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/ToolsReviewDialogs.kt:1770</code> |
| <code>Unsaved comment draft</code> | <code>comments.recoveredDraft</code> |
| <code>Unsupported diagram</code> | <code>image.placeholder.diagram</code> |
| <code>Unsupported drawing canvas</code> | <code>image.placeholder.canvas</code> |
| <code>unsupported file type</code> | <code>canvas.dropReasonUnsupported</code> |
| <code>Unsupported graphic</code> | <code>image.placeholder.graphic</code> |
| <code>Unsupported image format ({format})</code> | <code>image.unsupportedFormat</code> |
| <code>Unsupported shape</code> | <code>image.placeholder.shape</code> |
| <code>Unsupported shape group</code> | <code>image.placeholder.group</code> |
| <code>Unsupported text box</code> | <code>image.placeholder.textbox</code> |
| <code>Update downloaded and verified. Rocx will close and start the installer.</code> | <code>update.readyToInstall</code> |
| <code>Update Linked Template for New Language</code> | <code>proofing.switchTemplatePromptTitle</code> |
| <code>Use 255 characters or fewer.</code> | <code>chart.data.fieldErrors.tooLong</code> |
| <code>Vector shapes, VML graphics, charts, SmartArt, watermarks, custom wrap polygons, and image flips</code> | <code>odtSave.loss.drawingsAndShapes</code> |
| <code>Verifying download integrity (SHA-256)…</code> | <code>update.verifying</code> |
| <code>Version and OS details copied to clipboard.</code> | <code>about.copiedInfo</code> |
| <code>Version restored. A pre-restore snapshot was saved.</code> | <code>versionHistory.restoredNotice</code> |
| <code>View: {mode}</code> | <code>a11y.liveViewMode</code> |
| <code>Waiting for the latest changes…</code> | <code>collaboration.status.waiting</code> |
| <code>When off, moves appear as insertions and deletions. The editor cannot create moves.</code> | <code>revisionMarkup.trackMovesNote</code> |
| <code>Wordiness &amp; concise phrasing</code> | <code>proofing.rules.styleWordiness.title</code> |
| <code>Your last change could not be shared, so it was undone.</code> | <code>collaboration.status.editRefused</code> |
| <code>{count, plural, one {# more person} other {# more people}}</code> | <code>collaboration.moreParticipants</code> |
| <code>{count, plural, one {Compare recorded # change.} other {Compare recorded # changes.}}</code> | <code>compareDocuments.recorded</code> |
| <code>{feature} off</code> | <code>a11y.liveToggleOff</code> |
| <code>{feature} on</code> | <code>a11y.liveToggleOn</code> |

## Dialog messages

| English message | Translation key or source |
| --- | --- |
| <code>(No picture selected)</code> | <code>dialogs.watermark.noPictureSelected</code> |
| <code>A bookmark name starts with a letter.</code> | <code>dialogs.bookmark.nameInvalidStart</code> |
| <code>A Master Document can contain at most {max} subdocuments.</code> | <code>dialogs.convertMaster.errorMaxSubdocs</code> |
| <code>Add at least one subdocument split to continue.</code> | <code>dialogs.convertMaster.errorNoSplits</code> |
| <code>Attachments and external links are inert and never executed or fetched automatically.</code> | <code>dialogs.mediaOle.securityNotice</code> |
| <code>Cannot delete control</code> | <code>dialogs.contentControl.lockSdtLocked</code> |
| <code>Cannot delete or edit contents</code> | <code>dialogs.contentControl.lockSdtContentLocked</code> |
| <code>Cannot edit contents</code> | <code>dialogs.contentControl.lockContentLocked</code> |
| <code>Cannot modify a locked subdocument. Unlock it first.</code> | <code>dialogs.masterDocument.subdocLockedError</code> |
| <code>Column count must be between 1 and 63.</code> | <code>dialogs.convertTextTable.invalidCols</code> |
| <code>Continuation of a block from the previous page; cannot start a new subdocument here.</code> | <code>dialogs.convertMaster.continuationPageHint</code> |
| <code>Converting creates a new copy; your original document will not be modified.</code> | <code>dialogs.convertMasterPrompt.copyNote</code> |
| <code>Could not reach LanguageTool: {reason}</code> | <code>dialogs.settings.proofingLtUnreachable</code> |
| <code>Create Master Document?</code> | <code>dialogs.convertMasterPrompt.title</code> |
| <code>Created Master Document and {count} subdocuments (original unchanged).</code> | <code>dialogs.convertMaster.createdSummary</code> |
| <code>Created Master Document with {count} linked subdocuments.</code> | <code>dialogs.multiOpenPrompt.createdMasterBanner</code> |
| <code>Creates a new Master Document and subdocument copies in the selected folder. Your original document will not be modified.</code> | <code>dialogs.convertMaster.copyNotice</code> |
| <code>Document is protected; source changes are disabled.</code> | <code>dialogs.manageSources.readOnlyNote</code> |
| <code>Document is read-only; properties cannot be saved.</code> | <code>dialogs.docProps.readOnlyNote</code> |
| <code>Download failed: {reason}</code> | <code>dialogs.settings.proofingCatalogError</code> |
| <code>Downloaded {name} ({count} entries).</code> | <code>dialogs.settings.proofingCatalogInstalledThes</code> |
| <code>Downloaded {name} ({count} words).</code> | <code>dialogs.settings.proofingCatalogInstalledDict</code> |
| <code>Downloaded {name} ({languages} languages, {count} words).</code> | <code>dialogs.settings.proofingCatalogInstalledBundle</code> |
| <code>Enter a 6-digit hex color (for example #RRGGBB).</code> | <code>dialogs.validation.invalidColor</code> |
| <code>Enter a main index entry.</code> | <code>dialogs.markIndexEntry.invalidMain</code> |
| <code>Enter a single letter (A–Z) for the table identifier.</code> | <code>dialogs.markTocEntry.invalidIdentifier</code> |
| <code>Enter a single non-control delimiter character.</code> | <code>dialogs.convertTextTable.invalidCustomChar</code> |
| <code>Enter a unique ASCII tag (1–64 non-whitespace characters).</code> | <code>dialogs.manageSources.invalidTag</code> |
| <code>Enter a valid caption label.</code> | <code>dialogs.caption.invalidLabel</code> |
| <code>Enter a valid finite number.</code> | <code>dialogs.validation.invalidNumber</code> |
| <code>Enter a valid number.</code> | <code>dialogs.invalidNumber</code> |
| <code>Enter a valid positive number, +N/-N offset, or bookmark name.</code> | <code>dialogs.goTo.invalidInput</code> |
| <code>Enter a valid word without spaces.</code> | <code>dialogs.settings.customDictAddError</code> |
| <code>Enter cross-reference text.</code> | <code>dialogs.markIndexEntry.invalidCrossRef</code> |
| <code>Enter text for the table of contents entry.</code> | <code>dialogs.markTocEntry.invalidEntry</code> |
| <code>Enter valid data for the selected barcode format.</code> | <code>dialogs.barcode.invalidPayload</code> |
| <code>Exported redacted PDFs rasterize every page so removed text cannot be recovered.</code> | <code>dialogs.redaction.warningIrreversible</code> |
| <code>Exported sanitized PDF to {path}</code> | <code>dialogs.redaction.exportedSanitizedPdf</code> |
| <code>Failed to update associations: {message}</code> | <code>dialogs.settings.assocErrorStatus</code> |
| <code>Formula must start with '=' and use valid syntax and allowed functions.</code> | <code>dialogs.tableFormula.invalidFormula</code> |
| <code>Import details copied.</code> | <code>dialogs.importNotices.copied</code> |
| <code>Invalid endpoint: {reason}</code> | <code>dialogs.settings.proofingLtInvalidEndpoint</code> |
| <code>Invalid name or value for the selected property type.</code> | <code>dialogs.docProps.customInvalid</code> |
| <code>Link at least one subdocument before applying a template to all subdocuments.</code> | <code>dialogs.masterTemplate.errorNoSubdocs</code> |
| <code>Locked</code> | <code>dialogs.masterDocument.badgeLocked</code> |
| <code>Master document edits require an editable document without Track Changes.</code> | <code>dialogs.masterDocument.readOnlyNote</code> |
| <code>Matching .aff file not found for "{dic}". Select a matching .aff file.</code> | <code>dialogs.settings.proofingInstallPickAff</code> |
| <code>No comments</code> | <code>dialogs.print.commentsNone</code> |
| <code>No custom properties.</code> | <code>dialogs.docProps.customEmpty</code> |
| <code>No dataset loaded. Select a local CSV or JSON file to begin.</code> | <code>dialogs.mailMerge.noData</code> |
| <code>No file chosen yet.</code> | <code>dialogs.mediaOle.selectedEmpty</code> |
| <code>No hidden metadata or personal identifiers found.</code> | <code>dialogs.privacy.cleanNotice</code> |
| <code>No import notices match this filter.</code> | <code>dialogs.importNotices.empty</code> |
| <code>No linked subdocuments yet. Add .docx chapters to assemble a master book.</code> | <code>dialogs.masterDocument.empty</code> |
| <code>No matching commands found.</code> | <code>dialogs.settings.keyboardEmptySearch</code> |
| <code>No matching sources.</code> | <code>dialogs.manageSources.emptyList</code> |
| <code>No matching targets found.</code> | <code>dialogs.crossReference.noTargets</code> |
| <code>No raster images can be compressed further.</code> | <code>dialogs.compressImage.noSavings</code> |
| <code>No redaction marks added yet. Select text or blocks and mark them for redaction.</code> | <code>dialogs.redaction.empty</code> |
| <code>No sources in document yet. Add a source first.</code> | <code>dialogs.insertCitation.emptySources</code> |
| <code>No suggestions</code> | <code>dialogs.spelling.noSuggestions</code> |
| <code>No symbols match your search.</code> | <code>dialogs.insertSymbol.emptySearch</code> |
| <code>No synonyms found for "{word}".</code> | <code>dialogs.thesaurus.noResults</code> |
| <code>No tab stops set.</code> | <code>dialogs.paragraph.tabEmpty</code> |
| <code>No unlinked text boxes available</code> | <code>dialogs.shapeProperties.noTargets</code> |
| <code>One or more expanded subdocuments have unsaved changes.</code> | <code>dialogs.masterDocument.unsavedSubdocsError</code> |
| <code>One or more target files already exist. Choose another folder or prefix, or enable overwrite.</code> | <code>dialogs.convertMaster.errorExists</code> |
| <code>Only .docx files can be linked as subdocuments ({docxCount} of {totalCount} selected).</code> | <code>dialogs.multiOpenPrompt.docxOnlyNote</code> |
| <code>Only label and number</code> | <code>dialogs.crossReference.labelAndNumber</code> |
| <code>Opened {count} documents in new editor windows.</code> | <code>dialogs.multiOpenPrompt.openedEditorsBanner</code> |
| <code>Printable character shortcuts require Ctrl, Alt, or Cmd.</code> | <code>dialogs.settings.keyboardInvalidChord</code> |
| <code>Privacy metadata removed cleanly.</code> | <code>dialogs.privacy.scrubComplete</code> |
| <code>Properties cannot exceed 4,096 bytes or contain invalid XML characters.</code> | <code>dialogs.docProps.invalidField</code> |
| <code>Read-Only</code> | <code>dialogs.masterDocument.badgeReadOnly</code> |
| <code>Record {current} of {total}</code> | <code>dialogs.mailMerge.recordStatus</code> |
| <code>Remote servers receive paragraph text over plain HTTP. Use only with trusted servers.</code> | <code>dialogs.settings.proofingAllowRemoteWarning</code> |
| <code>Removed extended pack {name}.</code> | <code>dialogs.settings.proofingCatalogRemoved</code> |
| <code>Select a .dotx or .docx template file.</code> | <code>dialogs.masterTemplate.errorTemplateRequired</code> |
| <code>Select a bookmark for the page range.</code> | <code>dialogs.markIndexEntry.invalidBookmark</code> |
| <code>Select a command above to change its shortcut.</code> | <code>dialogs.settings.keyboardNoSelection</code> |
| <code>Select a source before inserting a citation.</code> | <code>dialogs.insertCitation.noSelection</code> |
| <code>Select a target folder for the Master Document and subdocuments.</code> | <code>dialogs.convertMaster.errorFolderRequired</code> |
| <code>Select a target item.</code> | <code>dialogs.crossReference.noTarget</code> |
| <code>Select at least one .docx file to create a Master Document.</code> | <code>dialogs.multiOpenPrompt.noDocxError</code> |
| <code>Select at least one export format.</code> | <code>dialogs.batchExport.noFormats</code> |
| <code>Selected files are linked as subdocuments in a new Master Document; original files are not modified.</code> | <code>dialogs.multiOpenPrompt.nonDestructiveNote</code> |
| <code>Syntax error at offset {offset}: {message}</code> | <code>dialogs.equation.syntaxErrorOffset</code> |
| <code>Target files cannot overwrite the currently open original document.</code> | <code>dialogs.convertMaster.errorOriginalCollision</code> |
| <code>Target: {writable} unlocked subdocuments will be updated ({locked} locked or read-only will be skipped).</code> | <code>dialogs.masterTemplate.scopeSummaryWithLocked</code> |
| <code>The bookmark could not be changed.</code> | <code>dialogs.bookmark.refused</code> |
| <code>The picture could not be read.</code> | <code>dialogs.watermark.pictureFailed</code> |
| <code>The watermark could not be applied.</code> | <code>dialogs.watermark.refused</code> |
| <code>This document has no bookmarks.</code> | <code>dialogs.bookmark.empty</code><br><code>navigation.goTo.empty</code> |
| <code>This document has {pages} pages and {chapters} detected chapters. Splitting it into a Master Document with smaller subdocuments can improve navigation and editing performance.</code> | <code>dialogs.convertMasterPrompt.message</code> |
| <code>This document has {pages} pages, {chapters} detected chapters, and a Table of Contents or Index. Splitting it into a Master Document with smaller subdocuments can improve navigation and editing performance.</code> | <code>dialogs.convertMasterPrompt.messageWithTocIndex</code> |
| <code>This document is already a Master Document.</code> | <code>dialogs.convertMaster.errorAlreadyMaster</code> |
| <code>This field is required.</code> | <code>dialogs.validation.required</code><br><code>validation.requiredField</code> |
| <code>Those values cannot be applied here.</code> | <code>dialogs.paragraph.refused</code> |
| <code>Updated document-type associations ({count} format(s)).</code> | <code>dialogs.settings.assocAppliedStatus</code> |
| <code>Updated Master Document and {updated} subdocuments ({skipped} locked or read-only skipped).</code> | <code>dialogs.masterTemplate.resultSummaryWithMasterAndSkipped</code> |
| <code>Updated Master Document and {updated} subdocuments.</code> | <code>dialogs.masterTemplate.resultSummaryWithMaster</code> |
| <code>Updated {updated} subdocuments ({skipped} locked or read-only skipped).</code> | <code>dialogs.masterTemplate.resultSummaryWithSkipped</code> |
| <code>Updated {updated} subdocuments.</code> | <code>dialogs.masterTemplate.resultSummary</code> |
| <code>Use only letters, digits, and underscores.</code> | <code>dialogs.bookmark.nameInvalidCharacter</code> |
| <code>Value is outside the valid range ({min} to {max}).</code> | <code>dialogs.validation.outOfRange</code> |
| <code>You selected {count} documents. Create a new Master Document with these files linked as subdocuments, or open each document in a new editor window?</code> | <code>dialogs.multiOpenPrompt.message</code> |

## Unavailable actions

| English message | Translation key or source |
| --- | --- |
| <code>A chart can be copied, cut, or pasted only on its own, not with other content.</code> | <code>disabledReason.chartClipboard</code> |
| <code>A content control locks this text, so you can't break a section here.</code> | <code>disabledReason.lockedContentBreak</code> |
| <code>A locked or linked content control holds the next section, so this break can't change it.</code> | <code>disabledReason.lockedSectionBreak</code> |
| <code>A merged cell splits only into a number of rows that divides evenly into its rows</code> | <code>disabledReason.splitRowsNotDivisor</code> |
| <code>A picture is selected. Place the cursor in text to insert a picture.</code> | <code>disabledReason.pictureSelected</code> |
| <code>A shape inside a group does not move, resize, or delete on its own. Press Escape to select the group.</code> | <code>disabledReason.groupMemberMove</code> |
| <code>A shape inside a group takes its wrap, alt text, and properties from the group. Press Escape to select the group.</code> | <code>disabledReason.groupMemberProperties</code> |
| <code>A table of contents goes in the document body.</code> | <code>disabledReason.bodyOnlyToc</code> |
| <code>Bookmarks can't be added here</code> | <code>disabledReason.noBookmarkDialog</code> |
| <code>Cell merge is not supported</code> | <code>disabledReason.mergeUnsupported</code> |
| <code>Cell split is not supported</code> | <code>disabledReason.splitUnsupported</code> |
| <code>Comments can't be added here</code> | <code>disabledReason.noCommentDraftView</code> |
| <code>Compare documents is not available in a shared editing session.</code> | <code>disabledReason.compareCollaboration</code><br><code>compareDocuments.errors.collaboration</code> |
| <code>Content controls lock every remaining change, so this action would change locked content. Ask the document owner to remove the locks.</code> | <code>disabledReason.reviewLockedChanges</code> |
| <code>Copy formatting from somewhere first</code> | <code>disabledReason.noCopiedFormatting</code> |
| <code>Document is already a Master Document</code> | <code>disabledReason.alreadyMasterDocument</code> |
| <code>Editing an equation is unavailable in suggesting mode</code> | <code>disabledReason.equationSuggesting</code> |
| <code>Enable this feature group in Settings &gt; Features to use this action.</code> | <code>disabledReason.featureHidden</code> |
| <code>Every remaining change is in a content control bound to external data, so the changes cannot be accepted or rejected here. Ask the document owner to update the linked data.</code> | <code>disabledReason.reviewBoundChanges</code> |
| <code>Footnotes and endnotes are added from the document body.</code> | <code>disabledReason.bodyOnlyNote</code> |
| <code>Go To isn't available here</code> | <code>disabledReason.noGoToView</code> |
| <code>Hide whitespace is only available in Print Layout with Single Page view.</code> | <code>disabledReason.hideWhitespacePrintSingleOnly</code> |
| <code>Image changes are unavailable in suggesting mode</code> | <code>disabledReason.imageSuggesting</code> |
| <code>In suggesting mode, remove the whole equation block instead of one equation</code> | <code>disabledReason.equationSuggestingDisplay</code> |
| <code>Linear editing would lose this equation's formatting</code> | <code>disabledReason.equationSourceFormatting</code> |
| <code>Links can't be added here</code> | <code>disabledReason.noLinkView</code> |
| <code>No content control is selected</code> | <code>disabledReason.noContentControl</code> |
| <code>No document is loaded</code> | <code>disabledReason.noDocument</code> |
| <code>No image is selected</code> | <code>disabledReason.noDrawing</code> |
| <code>None of the changes shown can be resolved. Open a change to see why.</code> | <code>disabledReason.reviewUnresolvable</code> |
| <code>Open a header or footer to insert a page number.</code> | <code>disabledReason.furnitureOnlyPageField</code> |
| <code>Section breaks go in the document body.</code> | <code>disabledReason.bodyOnlySectionBreak</code> |
| <code>Section breaks go outside a table.</code> | <code>disabledReason.tableCellSectionBreak</code> |
| <code>Select a range before adding a comment</code> | <code>disabledReason.commentSelection</code> |
| <code>Select one cell to split it</code> | <code>disabledReason.splitNeedsOneCell</code> |
| <code>Select some text to copy its formatting</code> | <code>disabledReason.nothingToCopyFormatting</code> |
| <code>Select some text to paint</code> | <code>disabledReason.nothingToPaint</code> |
| <code>Select two or more cells that form a rectangle to merge them</code> | <code>disabledReason.mergeNeedsRectangle</code> |
| <code>Select two or more cells to merge them</code> | <code>disabledReason.mergeNeedsSelection</code> |
| <code>Selecting a whole table column is unavailable</code> | <code>disabledReason.selectTableColumnUnsupported</code> |
| <code>Selecting a whole table row is unavailable</code> | <code>disabledReason.selectTableRowUnsupported</code> |
| <code>Some selected changes cannot be resolved. Open a change to see why, or decide the other changes without requiring all of them.</code> | <code>disabledReason.reviewSomeUnresolvable</code> |
| <code>Suggesting needs an author. Set the author in the editor configuration.</code> | <code>disabledReason.suggestingNeedsAuthor</code> |
| <code>The cell is too narrow to split into that many columns</code> | <code>disabledReason.cellTooNarrow</code> |
| <code>The copied chart is no longer available. Copy the chart again.</code> | <code>disabledReason.chartClipboardStale</code> |
| <code>The editor is not ready</code> | <code>disabledReason.editorNotReady</code> |
| <code>The selection can't be indented any further</code> | <code>disabledReason.cannotIndentFurther</code> |
| <code>The selection is already at the outermost level</code> | <code>disabledReason.outermostLevel</code> |
| <code>There are no changes to review.</code> | <code>disabledReason.noReviewChanges</code> |
| <code>There are no comments in this document.</code> | <code>disabledReason.noComments</code> |
| <code>There is no version history for this document.</code> | <code>disabledReason.noVersionHistory</code> |
| <code>There is nothing to redo</code> | <code>disabledReason.nothingToRedo</code> |
| <code>There is nothing to undo</code> | <code>disabledReason.nothingToUndo</code> |
| <code>These cells have a tracked change. Accept or reject it first.</code> | <code>disabledReason.cellHasRevision</code> |
| <code>These changes would also resolve changes the filter hides. Clear the filter to review them first.</code> | <code>disabledReason.reviewHiddenChanges</code> |
| <code>These changes would also resolve changes you did not select. Decide each change on its own.</code> | <code>disabledReason.reviewOtherChanges</code> |
| <code>This command is unavailable</code> | <code>disabledReason.unavailable</code> |
| <code>This content is bound to data and cannot change</code> | <code>disabledReason.boundParagraphFormat</code> |
| <code>This content is locked</code> | <code>disabledReason.contentLocked</code> |
| <code>This content is locked; only alignment, indents, spacing, and line and page breaks can change</code> | <code>disabledReason.lockedParagraphFormat</code> |
| <code>This control is not connected to an editor command</code> | <code>disabledReason.notWired</code> |
| <code>This diagram can't be resized. Its saved drawing is shared with another diagram or can't scale to that size.</code> | <code>disabledReason.diagramRescale</code> |
| <code>This document has no review authors</code> | <code>disabledReason.noReviewAuthors</code> |
| <code>This document is open for viewing</code> | <code>disabledReason.viewing</code> |
| <code>This document permits edits only as tracked changes</code> | <code>disabledReason.trackedOnly</code> |
| <code>This equation has no linear form, so it cannot be replaced from text</code> | <code>disabledReason.equationNoLinearForm</code> |
| <code>This image is locked</code> | <code>disabledReason.drawingLocked</code> |
| <code>This is a chart. You can change its size, position, wrapping, and alt text.</code> | <code>disabledReason.chartFrame</code> |
| <code>This is a chart. You can delete it, but you can't edit it as a picture.</code> | <code>disabledReason.chartDrawing</code> |
| <code>This is a diagram. You can change its size, position, wrapping, and alt text.</code> | <code>disabledReason.diagramFrame</code> |
| <code>This table has a cell that doesn't fit its column grid</code> | <code>disabledReason.tableGridUnplaceable</code> |
| <code>This table has no column grid, so the cell splits only into a number of columns that divides the columns it spans</code> | <code>disabledReason.splitNeedsGrid</code> |
| <code>This table uses an older kind of merged cell that can't be changed here</code> | <code>disabledReason.legacyMerge</code> |
| <code>This value is not valid for the command</code> | <code>disabledReason.invalidValue</code> |
| <code>Turn off suggesting to delete the whole table, or delete its rows one at a time. Deleting a whole table can't be suggested.</code> | <code>disabledReason.tableDeleteSuggesting</code> |
| <code>Turn off suggesting to insert this section break. It changes where the next section starts, which can't be suggested.</code> | <code>disabledReason.suggestingSectionBreak</code> |
| <code>Turn off suggesting to merge or split cells. These changes can't be suggested.</code> | <code>disabledReason.cellStructureSuggesting</code> |
| <code>Turn off suggesting to move the table. Moving a table can't be suggested.</code> | <code>disabledReason.tableMoveSuggesting</code> |

## Desktop and startup

| English message | Translation key or source |
| --- | --- |
| <code>`--edit-template` cannot be combined with `--new-from-template`</code> | <code>apps/rocx/src/cli.rs:383</code> |
| <code>`--open-as-copy` cannot be combined with positional paths, `--new-from-template`, or `--edit-template`</code> | <code>apps/rocx/src/cli.rs:390</code> |
| <code>Action '{action_id}' is not available.</code> | <code>apps/rocx/src/ui/library.rs:71</code> |
| <code>API host `{host}` is not allowlisted</code> | <code>apps/rocx/src/updater/download_verify.rs:121</code> |
| <code>argument count exceeds limit ({MAX_CLI_ARGS})</code> | <code>apps/rocx/src/cli.rs:131</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:131</code><br><code>apps/rocx-installer/src/cli.rs:218</code> |
| <code>attached template blocked</code> | <code>apps/rocx/src/native_io/execute.rs:615</code> |
| <code>bundle missing declared language `{}`</code> | <code>apps/rocx/src/pack_download.rs:457</code> |
| <code>bundle zip must not contain directories or symlinks</code> | <code>apps/rocx/src/pack_download.rs:338</code> |
| <code>cannot access folder `{}`: {err}</code> | <code>apps/rocx/src/native_io/execute.rs:730</code> |
| <code>cannot combine a positional document path with `--new-from-template`</code> | <code>apps/rocx/src/cli.rs:378</code> |
| <code>cannot remove bundled compliance package '{}'</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:874</code> |
| <code>cannot remove bundled dictionary pack '{}'</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:704</code> |
| <code>cannot remove bundled thesaurus pack '{key}'</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:791</code> |
| <code>Cannot resolve relative subdocument `{trimmed}` because the master document is not saved.</code> | <code>apps/rocx/src/native_io/execute.rs:819</code> |
| <code>Clipboard does not contain license text.</code> | <code>apps/rocx/src/ui/dialogs/proofing_templates/about.rs:300</code> |
| <code>clipboard HTML exceeds {MAX_CLIPBOARD_BYTES} bytes</code> | <code>apps/rocx/src/native_io/save_target_session.rs:95</code> |
| <code>clipboard image dimensions {width}x{height} exceed 1..={MAX_IMAGE_DIMENSION_PX}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:117</code> |
| <code>clipboard plain text exceeds {MAX_CLIPBOARD_BYTES} bytes</code> | <code>apps/rocx/src/native_io/save_target_session.rs:88</code> |
| <code>clipboard PNG exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes</code> | <code>apps/rocx/src/native_io/save_target_session.rs:102</code> |
| <code>clipboard unavailable</code> | <code>apps/rocx/src/ui/dialogs/dialog_content_footer.rs:720</code> |
| <code>combined dictionary size exceeds MAX_DICTIONARY_BYTES ({MAX_DICTIONARY_BYTES})</code> | <code>apps/rocx/src/pack_download.rs:227</code> |
| <code>compliance pack `{}` is not valid UTF-8</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:833</code> |
| <code>content-length {len_hdr} exceeds {max_bytes} bytes</code> | <code>apps/rocx/src/updater.rs:469</code> |
| <code>Copy verification failed, source retained</code> | <code>apps/rocx/src/document_library/transfers.rs:135</code> |
| <code>Crash log could not be written to:\n{}\nReason: {err}</code> | <code>apps/rocx/src/crash_notice.rs:107</code> |
| <code>custom dictionary word must not be empty</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:444</code><br><code>apps/rocx/src/profile/dialog_window_bounds.rs:473</code> |
| <code>decoded RGBA image {expected} bytes exceeds {MAX_IMAGE_ALLOC_BYTES}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:126</code> |
| <code>dictionary `{key}` exceeds byte cap ({MAX_DICTIONARY_BYTES})</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:596</code> |
| <code>dictionary exceeds byte cap ({MAX_DICTIONARY_BYTES})</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:534</code> |
| <code>dictionary file `{}` is not valid UTF-8</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:511</code><br><code>apps/rocx/src/profile/dialog_window_bounds.rs:517</code> |
| <code>document path must not be empty</code> | <code>apps/rocx/src/cli.rs:355</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:284</code><br><code>apps/rocx-cli/src/cli.rs:481</code> |
| <code>document requires Save As before saving</code> | <code>apps/rocx/src/native_io/execute.rs:247</code> |
| <code>download host `{host}` is not allowlisted</code> | <code>apps/rocx/src/updater/download_verify.rs:140</code> |
| <code>dropped path is not a regular file</code> | <code>apps/rocx/src/ui/canvas/columns_info.rs:462</code> |
| <code>encoded PNG {} bytes exceeds {MAX_CLIPBOARD_IMAGE_BYTES}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:146</code> |
| <code>expression exceeds maximum length</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:27</code> |
| <code>expression exceeds nesting depth</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:28</code> |
| <code>failed to decode GitHub releases JSON: {err}</code> | <code>apps/rocx/src/updater/download_verify.rs:313</code> |
| <code>failed to insert subdocuments</code> | <code>apps/rocx/src/ui/dialogs/multi_open_dialog.rs:187</code> |
| <code>failed to launch file manager for `{}`: {err}</code> | <code>apps/rocx/src/native_io/execute.rs:747</code> |
| <code>failed to open startup session: {err}</code> | <code>apps/rocx/src/launcher.rs:187</code><br><code>apps/rocx/src/launcher.rs:290</code> |
| <code>failed to start control server: {err}</code> | <code>apps/rocx/src/launcher.rs:106</code> |
| <code>file size {size_bytes} exceeds {MAX_EXTERNAL_DROP_FILE_BYTES} bytes</code> | <code>apps/rocx/src/ui/canvas/columns_info.rs:473</code> |
| <code>Folder link or unavailable folder</code> | <code>apps/rocx/src/document_library/transfers.rs:87</code> |
| <code>GitHub API rate limit or access denied (HTTP {status})</code> | <code>apps/rocx/src/updater/download_verify.rs:61</code> |
| <code>heading paragraph `{target_paragraph_id:?}` no longer exists</code> | <code>apps/rocx/src/ui/ribbon/format_override_entry.rs:135</code> |
| <code>How to recover your document(s):\n1. Reopen {app}. AutoRecover saves snapshots every {} seconds while you edit and will automatically open the Document Recovery dialog on startup.\n2. Select "Restore Recovered Document" for each draft you want to keep, then save it with File -&gt; Save As.\n3. AutoRecover snapshots are stored in:\n   {recovery_dir}\n   You can copy this folder before restarting if you want a manual backup.</code> | <code>apps/rocx/src/crash_notice.rs:119</code> |
| <code>installed dictionary count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:606</code> |
| <code>instance id must contain only ASCII `[A-Za-z0-9._-]`</code> | <code>apps/rocx/src/cli.rs:110</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:29</code> |
| <code>invalid bundle zip: {e}</code> | <code>apps/rocx/src/pack_download.rs:320</code> |
| <code>invalid current version `{current_version}`</code> | <code>apps/rocx/src/updater/download_verify.rs:222</code> |
| <code>Invalid document path</code> | <code>apps/rocx/src/document_library/transfers.rs:77</code> |
| <code>invalid file URI `{raw}`</code> | <code>apps/rocx/src/cli.rs:360</code> |
| <code>invalid host in `{url}`</code> | <code>apps/rocx/src/updater/download_verify.rs:110</code> |
| <code>invalid ICO header reserved/type fields</code> | <code>apps/rocx/src/win_res.rs:95</code> |
| <code>invalid locale tag `{raw}`</code> | <code>apps/rocx/src/cli.rs:271</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:703</code> |
| <code>invalid numeric expression</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:29</code> |
| <code>invalid PNG header: {err}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:164</code> |
| <code>invalid port in `{url}`</code> | <code>apps/rocx/src/updater/download_verify.rs:101</code> |
| <code>Invalid tab index: {trimmed}</code> | <code>apps/rocx/src/ui/dialogs/formatting_dialogs/cc_validation_section.rs:319</code> |
| <code>invalid URL authority in `{url}`</code> | <code>apps/rocx/src/updater/download_verify.rs:94</code> |
| <code>invalid version `{}`</code> | <code>apps/rocx/src/updater/download_verify.rs:405</code> |
| <code>invalid XML 1.0 character in equation</code> | <code>apps/rocx/src/ui/dialogs/formatting_dialogs/equation_state.rs:191</code> |
| <code>Invalid {label} number: {trimmed}</code> | <code>apps/rocx/src/ui/dialogs/formatting_dialogs/cc_validation_section.rs:308</code> |
| <code>length must be 1..={MAX_CONTROL_INSTANCE_LEN} bytes</code> | <code>apps/rocx/src/cli.rs:95</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:14</code> |
| <code>Linux update archive missing `rocx-installer` or `payload.zip`</code> | <code>apps/rocx/src/updater/download_verify.rs:519</code> |
| <code>master document cannot exceed {} subdocuments</code> | <code>apps/rocx/src/ui/dialogs/formatting_dialogs/master.rs:67</code> |
| <code>missing .aff catalog entry</code> | <code>apps/rocx/src/pack_download.rs:212</code> |
| <code>missing .dat catalog entry</code> | <code>apps/rocx/src/pack_download.rs:250</code> |
| <code>missing .dic catalog entry</code> | <code>apps/rocx/src/pack_download.rs:217</code> |
| <code>missing bundle zip catalog entry</code> | <code>apps/rocx/src/pack_download.rs:285</code> |
| <code>Missing directory</code> | <code>apps/rocx/src/document_library/transfers.rs:81</code> |
| <code>missing painted first page</code> | <code>apps/rocx/src/ui/template_previews.rs:365</code> |
| <code>missing SHA-256 digest for `{}`</code> | <code>apps/rocx/src/updater/download_verify.rs:415</code> |
| <code>missing subdocument target</code> | <code>apps/rocx/src/ui/outline_view/outline_master_toolbar.rs:177</code> |
| <code>missing update parent dir</code> | <code>apps/rocx/src/updater/download_verify.rs:749</code> |
| <code>OS clipboard HTML exceeds {MAX_CLIPBOARD_BYTES} bytes</code> | <code>apps/rocx/src/native_io/save_target_session.rs:56</code> |
| <code>OS clipboard text exceeds {MAX_CLIPBOARD_BYTES} bytes</code> | <code>apps/rocx/src/native_io/save_target_session.rs:33</code> |
| <code>path `{}` is not a directory</code> | <code>apps/rocx/src/native_io/execute.rs:740</code> |
| <code>path must not be empty</code> | <code>apps/rocx/src/cli.rs:244</code><br><code>apps/rocx-cli/src/cli/mail_merge_flag.rs:600</code><br><code>apps/rocx-cli/src/cli.rs:453</code> |
| <code>PNG decode failed: {err}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:184</code> |
| <code>PNG dimensions {width}x{height} exceed 1..={MAX_IMAGE_DIMENSION_PX}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:170</code> |
| <code>PNG encode failed: {err}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:143</code> |
| <code>PNG encode failed: {e}</code> | <code>apps/rocx/src/ui/template_previews.rs:630</code> |
| <code>PNG RGBA buffer {alloc_bytes} bytes exceeds {MAX_IMAGE_ALLOC_BYTES}</code> | <code>apps/rocx/src/native_io/save_target_session.rs:179</code> |
| <code>Recovered draft opened as Untitled. Save As to keep changes.</code> | <code>apps/rocx/src/ui/picked_file.rs:188</code> |
| <code>redirect {status} missing Location header</code> | <code>apps/rocx/src/updater.rs:394</code> |
| <code>result is not finite</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:33</code> |
| <code>rocx: AutoRecover disabled: {err}</code> | <code>apps/rocx/src/launcher.rs:90</code> |
| <code>rocx: failed to open Rocx SDI window: {err}</code> | <code>apps/rocx/src/launcher.rs:231</code> |
| <code>rocx: failed to open SDI window: {err}</code> | <code>apps/rocx/src/launcher.rs:491</code> |
| <code>rocx: failed to open splashscreen, opening main window: {err}</code> | <code>apps/rocx/src/launcher.rs:259</code> |
| <code>selected language `{lang}` is not a member of `{}`</code> | <code>apps/rocx/src/pack_download.rs:308</code> |
| <code>settings.json encode failed: {e}</code> | <code>apps/rocx/src/profile.rs:609</code> |
| <code>settings.json invalid: {e}</code> | <code>apps/rocx/src/profile.rs:558</code> |
| <code>settings.json size {} exceeds cap {MAX_SETTINGS_JSON_BYTES}</code> | <code>apps/rocx/src/profile.rs:612</code> |
| <code>SHA256SUMS.txt is not valid UTF-8: {err}</code> | <code>apps/rocx/src/updater/download_verify.rs:465</code> |
| <code>tar uncompressed size exceeds {MAX_TAR_EXTRACTED_BYTES} bytes</code> | <code>apps/rocx/src/updater/download_verify.rs:562</code> |
| <code>target folder does not exist: {}</code> | <code>apps/rocx/src/native_io/execute.rs:412</code> |
| <code>thesaurus exceeds byte cap ({MAX_THESAURUS_BYTES})</code> | <code>apps/rocx/src/profile/dialog_window_bounds.rs:751</code> |
| <code>unexpected file `{name}` in dictionary bundle</code> | <code>apps/rocx/src/pack_download.rs:351</code> |
| <code>unexpected redirect from GitHub API</code> | <code>apps/rocx/src/updater.rs:386</code> |
| <code>unsaved changes</code> | <code>apps/rocx/src/chrome_router/dialog_slot.rs:84</code><br><code>apps/rocx/src/ui/dialogs/formatting_dialogs/master.rs:19</code> |
| <code>unsupported file extension</code> | <code>apps/rocx/src/ui/canvas/columns_info.rs:482</code> |
| <code>unsupported image extension for `{}`</code> | <code>apps/rocx/src/native_io/execute.rs:548</code> |
| <code>Updated document applied, but session reload failed: {err}</code> | <code>apps/rocx/src/ui/library.rs:130</code> |
| <code>Updated document bytes invalid: {err}</code> | <code>apps/rocx/src/ui/library.rs:137</code> |
| <code>{app} encountered an unexpected error and needs to close.</code> | <code>apps/rocx/src/crash_notice.rs:141</code> |
| <code>{app} encountered an unexpected error and needs to close.\nDetails: {summary}</code> | <code>apps/rocx/src/crash_notice.rs:139</code> |
| <code>{app} — Unexpected Error</code> | <code>apps/rocx/src/crash_notice.rs:136</code> |
| <code>{} target `{target_node:?}` no longer exists</code> | <code>apps/rocx/src/ui/object_navigator/object_navigator_operations.rs:171</code> |
| <code>{} — {error}</code> | <code>apps/rocx/src/document_library/transfers.rs:171</code> |
| <code>{}: failed to initialize profile: {err}</code> | <code>apps/rocx/src/launcher.rs:340</code> |
| <code>{}: failed to resolve profile dir: {err}</code> | <code>apps/rocx/src/launcher.rs:329</code> |
| <code>{}: {err}</code> | <code>apps/rocx/src/launcher.rs:317</code><br><code>apps/rocx/src/launcher.rs:373</code><br><code>apps/rocx/src/launcher.rs:389</code><br><code>apps/rocx-installer/src/lib.rs:15</code> |
| <code>⚠ {} · {error}</code> | <code>apps/rocx/src/ui/element.rs:697</code> |

## Android

| English message | Translation key or source |
| --- | --- |
| <code>$operation failed: $detail</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:225</code> |
| <code>') error(</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:291</code> |
| <code>Action failed</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:565</code> |
| <code>Action failed: ${err.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:1251</code> |
| <code>Audit log export failed: ${err.message}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:153</code> |
| <code>BCP-47 language tag must not be blank</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/a11y/LocaleSyncHelper.kt:48</code> |
| <code>chunkSize must be positive, got $chunkSize</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:182</code> |
| <code>Command `$cmdId` failed</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/FormattingDialogs.kt:1520</code> |
| <code>Command failed: ${err.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:1237</code> |
| <code>Compliance summary ready (MDM={}, protection={}).</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:488</code> |
| <code>Copied to clipboard</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/ui/WorkspaceScreen.kt:346</code> |
| <code>Document exceeds maximum allowed size of ${maxBytes / (1024 * 1024)} MiB</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/SafDocumentIO.kt:239</code> |
| <code>Document saved</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:825</code> |
| <code>Document size ($reported bytes) exceeds maximum allowed size (${maxBytes / (1024 * 1024)} MiB)</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/SafDocumentIO.kt:357</code> |
| <code>Download failed</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:244</code> |
| <code>Enter PKCS#12 passphrase to unlock credential.</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:191</code> |
| <code>Export failed: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:855</code> |
| <code>Exported ${formatId.uppercase()}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:853</code> |
| <code>Failed to export document for printing</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/RocxPrintAdapter.kt:89</code> |
| <code>Failed to initialize runtime: ${err.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:307</code> |
| <code>Failed to load selected file: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:925</code> |
| <code>Failed to open document: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:750</code> |
| <code>Failed to prepare print layout</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/RocxPrintAdapter.kt:54</code> |
| <code>Failed to read audit log: ${err.message}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/AuditLogExporter.kt:77</code> |
| <code>Failed to read PKCS#12 file: ${err.message}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:195</code> |
| <code>Failed to recover draft: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:672</code> |
| <code>Failed to switch view mode: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:1026</code> |
| <code>Failed to update canvas theme: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:1043</code> |
| <code>Failed to update page borders</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/FormattingDialogs.kt:856</code> |
| <code>Formatting Compatibility Warning</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/ToolsReviewDialogs.kt:1346</code> |
| <code>hardCapBytes must be positive, got $hardCapBytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:146</code> |
| <code>Image insert failed: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:900</code> |
| <code>Invalid boolean at $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/a11y/DocumentAccessibilityDelegate.kt:353</code><br><code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:377</code> |
| <code>Invalid null at $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/a11y/DocumentAccessibilityDelegate.kt:362</code><br><code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:386</code> |
| <code>Invalid pack descriptor</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:242</code> |
| <code>Invalid pack file metadata</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:184</code> |
| <code>Invalid pack id</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:190</code> |
| <code>Invalid PKCS#12 passphrase: ${err.message}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:381</code> |
| <code>Invalid recovery documentId `$documentId`</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/recovery/AutoRecoverCoordinator.kt:37</code> |
| <code>invalid slice offset=$offset length=$length for chunk size=${chunk.size}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:76</code> |
| <code>Invalid Unicode hex code point.</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/ObjectTableDialogs.kt:1020</code> |
| <code>IsolatedSandboxService unavailable: $failureReason</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:416</code> |
| <code>KeyChain alias must not be blank</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/KeyChainSigner.kt:54</code><br><code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/KeyChainSigner.kt:81</code> |
| <code>KeyChain lookup failed: ${err.message}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:328</code> |
| <code>KeyChain private key unavailable for alias '$alias'</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/KeyChainSigner.kt:83</code> |
| <code>License installation failed: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:956</code> |
| <code>License installed</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:954</code> |
| <code>Loaded PKCS#12 credential (${summary.commonName}, ${summary.keyAlgorithm}).</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:166</code> |
| <code>Mandatory template exceeds $MAX_TEMPLATE_BYTES bytes</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/MdmPolicyObserver.kt:150</code> |
| <code>maxBytes must be non-negative, got $maxBytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:66</code><br><code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:181</code> |
| <code>maxBytes must be positive</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/SafDocumentIO.kt:230</code><br><code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:98</code> |
| <code>maxResponseBytes must be positive</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:148</code> |
| <code>Missing checksums</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:175</code> |
| <code>Missing filenames</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:171</code> |
| <code>Missing maxBytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:177</code> |
| <code>Missing pack id</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:169</code> |
| <code>Missing URLs</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:173</code> |
| <code>No matches found.</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/ToolsReviewDialogs.kt:1832</code> |
| <code>Path segment must not be blank</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:66</code> |
| <code>Path segment must not contain NUL bytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:74</code> |
| <code>Path segment must not contain path separators</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:68</code> |
| <code>Path segment must not contain traversal tokens</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:71</code> |
| <code>Permission denied</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/IsolatedSandboxService.kt:224</code> |
| <code>PKCS#12 bundle exceeds $MAX_PKCS12_BYTES byte limit</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:499</code> |
| <code>PKCS#12 bundle must not be empty</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:498</code> |
| <code>PKCS#12 entry '$alias' does not contain a private key</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:422</code> |
| <code>PKCS#12 entry '$alias' does not contain an X.509 certificate</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:400</code> |
| <code>Printing service unavailable</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:866</code> |
| <code>Proofing pack downloads are blocked by enterprise MDM policy (block_external_network).</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:146</code> |
| <code>Proofing pack downloads are blocked by enterprise policy.</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:610</code> |
| <code>Queued proofing pack download: ${pack.displayName}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:608</code> |
| <code>Recovered draft</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:670</code> |
| <code>recoveryDir must not be blank</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/recovery/AutoRecoverCoordinator.kt:47</code> |
| <code>requestSize must be non-negative, got $requestSize</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:128</code> |
| <code>Ribbon shortcuts active — press Tab or tap any Ribbon control</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/ui/WorkspaceScreen.kt:379</code> |
| <code>sandbox request frame ${requestFrame.size} bytes exceeds maximum $maxRequestBytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:164</code> |
| <code>sandbox request frame must not be empty</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:158</code> |
| <code>Save failed: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:830</code> |
| <code>Selected KeyChain alias '${summary.alias}' (${summary.keyAlgorithm}).</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:325</code> |
| <code>SHA-256 Audit Chain Warning: ${auditCheck.reason ?:  "Tamper detected"}</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:416</code> |
| <code>thresholdBytes must be non-negative, got $thresholdBytes</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:129</code> |
| <code>timed out binding IsolatedSandboxService after ${connectTimeoutMs}ms</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:408</code> |
| <code>Unable to create blank document: ${t.message}</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/MainActivity.kt:716</code> |
| <code>Unable to open input stream for $uri</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/SafDocumentIO.kt:361</code> |
| <code>Unable to open output stream for $uri</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/io/SafDocumentIO.kt:372</code> |
| <code>Unable to open output stream for audit export</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:142</code> |
| <code>Unable to read selected PKCS#12 file</code> | <code>apps/rocx-android/app/src/proShared/kotlin/dev/rocx/pro/EditionActionsSheet.kt:177</code> |
| <code>Unexpected end of JSON</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:269</code> |
| <code>Unexpected end of JSON input</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:224</code> |
| <code>Unexpected trailing JSON content at index $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:216</code> |
| <code>Unsaved drafts were found from a previous session</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/dialogs/ToolsReviewDialogs.kt:1706</code> |
| <code>Unsupported connection type for $urlStr</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/proofing/PackDownloaderWorker.kt:267</code> |
| <code>Unsupported digest algorithm: $digestAlgorithm</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:468</code> |
| <code>Unsupported X.509 key algorithm: $keyAlgorithm</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/pro/EditionIntegration.kt:473</code> |
| <code>Version history is not available for this unsaved or temporary document.</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/ReviewAndVersionPanes.kt:640</code> |
| <code>X.509 signature manifest prepared for {signer_name}.</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:414</code> |
| <code>{label} export verified ({} bytes).</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:278</code> |

## Command line

| English message | Translation key or source |
| --- | --- |
| <code>`--instance` and `--key-hex` require `--connect`</code> | <code>apps/rocx-cli/src/cli.rs:503</code> |
| <code>`--story headers&#124;footers&#124;all` requires a file or template target (not `--connect`)</code> | <code>apps/rocx-cli/src/commands/inspect.rs:138</code> |
| <code>`convert` requires `&lt;input&gt;` and `&lt;output&gt;` paths</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:210</code> |
| <code>`convert` requires `&lt;output&gt;` path</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:214</code> |
| <code>`mail-merge` requires `--data &lt;csv&#124;json&gt;`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:396</code> |
| <code>`mail-merge` requires `--mode &lt;single-docx&#124;separate-docx&#124;single-pdf&#124;separate-pdf&gt;`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:400</code> |
| <code>`mail-merge` requires `--out &lt;path&gt;`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:406</code> |
| <code>`run` requires `--script &lt;script.json&gt;`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:322</code> |
| <code>bracketed host must not be empty</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:72</code> |
| <code>host before `:` must not be empty</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:65</code> |
| <code>invalid `--default-paper` value `{raw}` (expected `letter` or `a4`)</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:276</code> |
| <code>invalid host syntax `{raw_host}`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:80</code> |
| <code>missing subcommand; run `rocx-cli --help` for usage</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:144</code> |
| <code>must contain 64 lowercase hexadecimal digits</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:687</code> |
| <code>rocx-cli inspect: failed to write output: {io_err}</code> | <code>apps/rocx-cli/src/commands/inspect.rs:440</code> |
| <code>rocx-cli run: {} of {} script step(s) failed</code> | <code>apps/rocx-cli/src/commands/run.rs:119</code> |
| <code>rocx-cli: failed to serialize JSON output: {err}</code> | <code>apps/rocx-cli/src/commands/mod.rs:88</code> |
| <code>rocx-cli: failed to write stdout: {err}</code> | <code>apps/rocx-cli/src/commands/mod.rs:98</code> |
| <code>script {mode}: {total} total, {succeeded} succeeded, {failed} failed, {skipped} skipped</code> | <code>apps/rocx-cli/src/commands/run.rs:134</code> |
| <code>target must be a non-empty `&lt;port&gt;` or `&lt;host&gt;:&lt;port&gt;` without whitespace</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:44</code> |
| <code>TCP port must be in 1..=65535 (0 is not allowed)</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:96</code> |
| <code>unexpected argument `{}` after `{first}`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:155</code><br><code>apps/rocx-installer/src/cli.rs:250</code> |
| <code>unexpected extra argument `{extra}`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:183</code> |
| <code>unexpected extra positional argument `{raw}`</code> | <code>apps/rocx-cli/src/cli/mail_merge_flag.rs:293</code> |
| <code>{}: failed to write help output</code> | <code>apps/rocx-cli/src/lib.rs:106</code> |
| <code>{}: failed to write version output</code> | <code>apps/rocx-cli/src/lib.rs:114</code> |

## Installer

| English message | Translation key or source |
| --- | --- |
| <code>`associations` requires `--set &lt;spec&gt;` or `--clear`</code> | <code>apps/rocx-installer/src/cli.rs:406</code> |
| <code>cannot combine `--add-to-path` and `--no-path`</code> | <code>apps/rocx-installer/src/cli.rs:349</code> |
| <code>cannot combine `--set` and `--clear`</code> | <code>apps/rocx-installer/src/cli.rs:401</code> |
| <code>done ({}, dry_run={}): dir={} files={} formats=[{}]</code> | <code>apps/rocx-installer/src/cli.rs:611</code> |
| <code>note: {note}</code> | <code>apps/rocx-installer/src/cli.rs:619</code> |
| <code>payload path `{}` does not exist</code> | <code>apps/rocx-installer/src/cli.rs:493</code> |
| <code>platform={} scope={} installed={} dir={} formats=[{}]</code> | <code>apps/rocx-installer/src/cli.rs:594</code> |
| <code>Rocx is not currently installed for this scope.</code> | <code>apps/rocx-installer/src/gui/step.rs:102</code> |
| <code>Setup completed successfully.</code> | <code>apps/rocx-installer/src/gui/step.rs:410</code> |
| <code>Setup failed: {err}</code> | <code>apps/rocx-installer/src/gui/step.rs:388</code> |
| <code>unexpected argument `{extra}`</code> | <code>apps/rocx-installer/src/cli.rs:279</code> |
| <code>unexpected argument `{}` after `gui`</code> | <code>apps/rocx-installer/src/cli.rs:240</code> |
| <code>value must not be empty</code> | <code>apps/rocx-installer/src/cli.rs:290</code> |
| <code>{bin_name}: failed to open wizard window: {err}</code> | <code>apps/rocx-installer/src/gui.rs:471</code> |
| <code>{bin_name}: {err}</code> | <code>apps/rocx-installer/src/lib.rs:30</code> |

## Proofreading

| English message | Translation key or source |
| --- | --- |
| <code>Add space after '{ch}'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:454</code> |
| <code>Capitalize sentence start "{word}"</code> | <code>crates/rocx-proof/src/grammar.rs:267</code> |
| <code>Consider replacing "--" with an em dash "—"</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:620</code> |
| <code>Consider replacing "..." with ellipsis "…"</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:682</code> |
| <code>Did you mean "{suggestion}"?</code> | <code>crates/rocx-proof/src/grammar.rs:526</code><br><code>crates/rocx-proof/src/grammar.rs:554</code> |
| <code>French guillemets require an inner space after '«'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:224</code> |
| <code>French guillemets require an inner space before '»'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:242</code> |
| <code>French typography requires a space before '{ch}'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:206</code> |
| <code>German punctuation prohibits space before '{ch}'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:281</code> |
| <code>Multiple consecutive spaces</code> | <code>crates/rocx-proof/src/rules.rs:221</code> |
| <code>Possible passive voice: "{} {}"</code> | <code>crates/rocx-proof/src/grammar/composition.rs:59</code> |
| <code>Remove extra space before '{ch}'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:396</code> |
| <code>Repeated punctuation "{}"</code> | <code>crates/rocx-proof/src/grammar/punctuation.rs:191</code> |
| <code>Repeated word "{word}"</code> | <code>crates/rocx-proof/src/rules.rs:165</code> |
| <code>Subject-verb agreement: consider "{suggestion}"</code> | <code>crates/rocx-proof/src/grammar.rs:476</code> |
| <code>Unclosed Spanish opening '¡'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:328</code> |
| <code>Unclosed Spanish opening '¿'</code> | <code>crates/rocx-proof/src/grammar/past_participle_token.rs:308</code> |
| <code>Unclosed Spanish opening punctuation mark</code> | <code>crates/rocx-proof/src/grammar/punctuation.rs:75</code> |
| <code>Unexpected mixed casing in "{}"</code> | <code>crates/rocx-proof/src/grammar.rs:405</code> |
| <code>Unknown word "{token}"</code> | <code>crates/rocx-proof/src/engine.rs:248</code> |
| <code>Unpaired delimiter '{symbol}'</code> | <code>crates/rocx-proof/src/grammar.rs:353</code> |
| <code>Use "{suggestion}" before "{}"</code> | <code>crates/rocx-proof/src/grammar.rs:199</code> |
| <code>Wordy phrase; consider "{suggestion}"</code> | <code>crates/rocx-proof/src/grammar/composition.rs:117</code> |

## Document structure

| English message | Translation key or source |
| --- | --- |
| <code>.rels root element must be &lt;Relationships&gt; in OPC relationships namespace</code> | <code>crates/rocx-store/src/opc/relationships.rs:572</code> |
| <code>[Content_Types].xml root element must be &lt;Types&gt; in OPC content-types namespace</code> | <code>crates/rocx-store/src/opc/content_types.rs:828</code> |
| <code>`{}` is not a valid OPC `.rels` path</code> | <code>crates/rocx-store/src/opc/relationships.rs:614</code> |
| <code>conflicting Default content types for extension `{key}`: `{existing}` vs `{}`</code> | <code>crates/rocx-store/src/opc/content_types.rs:718</code> |
| <code>conflicting Override content types for `{key}`: `{existing}` vs `{}`</code> | <code>crates/rocx-store/src/opc/content_types.rs:799</code> |
| <code>deserialized package is missing main part `{}`</code> | <code>crates/rocx-store/src/package.rs:383</code> |
| <code>dropped undeclared prefixes from mc:Ignorable `{original}`</code> | <code>crates/rocx-store/src/tree/classify/convert_raw_element.rs:562</code> |
| <code>duplicate entry name in ZIP central directory</code> | <code>crates/rocx-store/src/opc/zip_io.rs:261</code> |
| <code>duplicate OPC part `{}`</code> | <code>crates/rocx-store/src/opc/zip_io.rs:287</code> |
| <code>duplicate OPC part `{}` on ZIP write</code> | <code>crates/rocx-store/src/opc/zip_io.rs:387</code> |
| <code>duplicate relationship Id `{}` under `{owner_label}`</code> | <code>crates/rocx-store/src/opc/relationships.rs:317</code> |
| <code>empty Extension attribute in [Content_Types].xml Default</code> | <code>crates/rocx-store/src/opc/content_types.rs:674</code> |
| <code>expected Word template (.dotx or .dotm) package, found {:?}</code> | <code>crates/rocx-store/src/templates/template.rs:279</code> |
| <code>invalid Default content type `{content_type}` for `{extension}`</code> | <code>crates/rocx-store/src/opc/content_types.rs:356</code> |
| <code>invalid Override content type `{content_type}` for `{}`</code> | <code>crates/rocx-store/src/opc/content_types.rs:392</code> |
| <code>invalid Relationship @TargetMode `{other}` on `{id}`</code> | <code>crates/rocx-store/src/opc/relationships.rs:518</code> |
| <code>main document part `{}` not found in archive</code> | <code>crates/rocx-store/src/package.rs:104</code> |
| <code>missing content type for main part `{}`</code> | <code>crates/rocx-store/src/package.rs:122</code> |
| <code>missing or empty Relationship @Id</code> | <code>crates/rocx-store/src/opc/relationships.rs:498</code> |
| <code>missing or empty Relationship @Type on `{id}`</code> | <code>crates/rocx-store/src/opc/relationships.rs:504</code> |
| <code>missing Relationship @Target on `{id}`</code> | <code>crates/rocx-store/src/opc/relationships.rs:509</code> |
| <code>package is missing `[Content_Types].xml`</code> | <code>crates/rocx-store/src/package.rs:63</code> |
| <code>relationship `{id}` of `{owner_label}` points to missing part `{}`; relationship removed</code> | <code>crates/rocx-store/src/package.rs:740</code> |
| <code>relationship `{}` on `{}` has no resolved internal target</code> | <code>crates/rocx-store/src/templates/copy_theme_part.rs:491</code> |
| <code>relationships part `{}` references missing owner `{}`; orphaned relationships part removed</code> | <code>crates/rocx-store/src/package.rs:689</code> |
| <code>required OPC part `{name}` has invalid content type</code> | <code>crates/rocx-store/src/opc/content_types.rs:326</code> |
| <code>required OPC part `{name}` has unconventional MIME type `{ct}`</code> | <code>crates/rocx-store/src/opc/content_types.rs:338</code> |
| <code>required OPC part `{name}` is missing a content type</code> | <code>crates/rocx-store/src/opc/content_types.rs:332</code> |
| <code>root `_rels/.rels` is missing `officeDocument` relationship</code> | <code>crates/rocx-store/src/package.rs:83</code> |
| <code>root `officeDocument` relationship cannot be External</code> | <code>crates/rocx-store/src/package.rs:88</code> |
| <code>source part `{}` is missing</code> | <code>crates/rocx-store/src/templates/copy_theme_part.rs:453</code> |
| <code>source REL_TYPE_THEME relationship has no resolved target</code> | <code>crates/rocx-store/src/templates/copy_theme_part.rs:584</code> |
| <code>subdocument media part `{}` is missing</code> | <code>crates/rocx-store/src/master_doc/copy_nested_part.rs:609</code> |
| <code>subdocument nested part `{}` is missing</code> | <code>crates/rocx-store/src/master_doc/copy_nested_part.rs:711</code> |
| <code>unresolved `officeDocument` target</code> | <code>crates/rocx-store/src/package.rs:97</code> |
| <code>unsupported main document content type `{main_ct}`</code> | <code>crates/rocx-store/src/package.rs:129</code> |
| <code>warning stream truncated: {dropped} warnings omitted</code> | <code>crates/rocx-store/src/errors.rs:292</code> |
| <code>{label} `{}` is not well-formed XML ({err}); kept as opaque bytes</code> | <code>crates/rocx-store/src/package.rs:555</code> |

## Import and export

| English message | Translation key or source |
| --- | --- |
| <code>ActiveX controls are inactive in Rocx and preserved as inert passthrough data without execution</code> | <code>crates/rocx-io/src/ooxml.rs:165</code> |
| <code>EPUB contained no readable content; created empty paragraph</code> | <code>crates/rocx-io/src/epub/ocf_epub_zip.rs:406</code> |
| <code>fast-saved (.doc fComplex) document imported via piece table</code> | <code>crates/rocx-io/src/doc/mod.rs:87</code> |
| <code>font {} could not be subset-embedded and fell back to outlines: {msg}</code> | <code>crates/rocx-io/src/pdf_export/mod.rs:374</code> |
| <code>interactive PDF form widgets were flattened for compliance export</code> | <code>crates/rocx-io/src/pdf_export/mod.rs:342</code> |
| <code>Macro-enabled package opened with macros inactive; no macro code is executed</code> | <code>crates/rocx-io/src/ooxml.rs:177</code> |
| <code>normalized macro-enabled template main content type to Word macro-enabled document (.docm)</code> | <code>crates/rocx-io/src/ooxml.rs:667</code> |
| <code>normalized main content type to Word macro-enabled document (.docm)</code> | <code>crates/rocx-io/src/ooxml.rs:679</code> |
| <code>normalized main content type to Word macro-enabled template (.dotm)</code> | <code>crates/rocx-io/src/ooxml.rs:746</code> |
| <code>normalized template main content type to Word document (.docx)</code> | <code>crates/rocx-io/src/ooxml.rs:544</code> |
| <code>omitted active DDE/MACROBUTTON field in binary DOC</code> | <code>crates/rocx-io/src/doc/builder/one_paragraph.rs:594</code> |
| <code>omitted unsupported HWPX spine item `{skipped}`</code> | <code>crates/rocx-io/src/hwpx/import/import_hwpx_package.rs:62</code> |
| <code>omitted unsupported legacy WMF/EMF/vector picture in DOC Data stream</code> | <code>crates/rocx-io/src/doc/media.rs:191</code> |
| <code>omitted {dropped_images} image(s) after reaching MAX_PDF_IMAGES ({MAX_PDF_IMAGES})</code> | <code>crates/rocx-io/src/pdf_import/xref_chain_encrypt.rs:78</code> |
| <code>page {}: OCR is disabled; scanned/image-only page preserved as embedded image</code> | <code>crates/rocx-io/src/pdf_import/structure/page_blocks.rs:87</code> |
| <code>page {}: skipped PDF rule grid exceeding MAX_PDF_TABLE_GRID ({MAX_PDF_TABLE_GRID})</code> | <code>crates/rocx-io/src/pdf_import/tables/ruled_table_component.rs:53</code> |
| <code>repaired truncated PDF missing %%EOF trailer marker</code> | <code>crates/rocx-io/src/pdf_import/xref_chain_encrypt.rs:86</code> |
| <code>replaced invalid XML 1.0 control characters in PDF text</code> | <code>crates/rocx-io/src/pdf_import/docx_builder.rs:76</code> |
| <code>skipped borderless PDF table exceeding MAX_PDF_TABLE_GRID ({MAX_PDF_TABLE_GRID})</code> | <code>crates/rocx-io/src/pdf_import/tables/columns.rs:161</code> |
| <code>skipped corrupted {kind_label} image in DOC Data stream</code> | <code>crates/rocx-io/src/doc/media.rs:216</code> |
| <code>stripped invalid XML 1.0 control characters during ODT export</code> | <code>crates/rocx-io/src/odt/export/xml.rs:25</code> |
| <code>stripped invalid XML control characters from binary DOC text</code> | <code>crates/rocx-io/src/doc/builder/xml.rs:204</code> |
| <code>stripped unsafe hyperlink URL `{raw_url}` in binary DOC</code> | <code>crates/rocx-io/src/doc/builder/one_paragraph.rs:618</code> |
| <code>stripped unsafe or unresolvable hyperlink target during ODT export</code> | <code>crates/rocx-io/src/odt/export/story/child.rs:649</code> |

## Safe loading

| English message | Translation key or source |
| --- | --- |
| <code>Blocked {} external URI reference(s) in embedded SVG.</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:645</code> |
| <code>Embedded font exceeds {MAX_EMBEDDED_FONT_BYTES} bytes and was ignored.</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:707</code> |
| <code>Embedded font SFNT validation failed: {err}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:740</code> |
| <code>Embedded image could not be decoded safely: {err}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:687</code> |
| <code>Embedded images, vector graphics, and embedded fonts were skipped in safe recovery mode.</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:488</code> |
| <code>Embedded ODTTF font failed validation: {err}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:720</code> |
| <code>Embedded ODTTF font is missing w:fontKey GUID and was ignored.</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:729</code> |
| <code>Embedded SVG could not be translated safely: {err}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:655</code> |
| <code>Embedded SVG failed offline validation and was replaced with a placeholder.</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:605</code> |
| <code>Embedded SVG failed predecoded command validation: {reason}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:617</code> |
| <code>sandbox worker panicked while decoding document</code> | <code>crates/rocx-sandbox/src/worker_dispatch.rs:66</code> |
| <code>Stripped unsafe embedded audio/video `{leaf}`: {err}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:823</code> |
| <code>Stripped unsafe embedded object `{leaf}`: {reason}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:803</code> |

## Additional diagnostics

These details may be included in another error or appear only in logs. Their visibility has not been verified.

| English message | Translation key or source |
| --- | --- |
| <code>'{}' is required.</code> | <code>apps/rocx/src/ui/dialogs/edition_action_dialog.rs:134</code> |
| <code>AES-256 passphrase must be at least 8 characters</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:307</code> |
| <code>AndroidBitmap_getInfo failed with code {info_rc}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:148</code> |
| <code>AndroidBitmap_lockPixels failed with code {lock_rc}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:166</code> |
| <code>association specification must not be empty</code> | <code>crates/rocx-install/src/catalog.rs:462</code> |
| <code>automatic updates are not supported on this platform</code> | <code>apps/rocx/src/updater.rs:168</code> |
| <code>bad command request: {0}</code> | <code>crates/rocx-commands/src/error.rs:23</code> |
| <code>bad control request</code> | <code>crates/rocx-contracts/src/errors.rs:80</code> |
| <code>binary DOC error: {0}</code> | <code>crates/rocx-io/src/error.rs:42</code> |
| <code>border style cannot be empty</code> | <code>apps/rocx/src/ui/dialogs/style_format_editors.rs:426</code> |
| <code>built-in style is protected</code> | <code>crates/rocx-store/src/errors.rs:174</code> |
| <code>cannot resolve incomplete atomic change group under active filter</code> | <code>crates/rocx-review/src/error.rs:15</code> |
| <code>certificate_pem contains null bytes</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:710</code> |
| <code>circular style basedOn inheritance chain</code> | <code>crates/rocx-store/src/errors.rs:171</code> |
| <code>clipboard payload exceeds safety cap: {0}</code> | <code>apps/rocx/src/native_io.rs:474</code> |
| <code>command execution failed: {0}</code> | <code>apps/rocx/src/native_io.rs:480</code> |
| <code>command failed: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:32</code> |
| <code>command rejected</code> | <code>crates/rocx-contracts/src/errors.rs:89</code> |
| <code>comment not found: {0}</code> | <code>crates/rocx-review/src/error.rs:21</code> |
| <code>container requires at least one block element</code> | <code>crates/rocx-store/src/errors.rs:168</code> |
| <code>content control is locked</code> | <code>crates/rocx-store/src/errors.rs:162</code> |
| <code>content control locks the targeted revision</code> | <code>crates/rocx-review/src/error.rs:9</code> |
| <code>control characters cannot be bound as shortcuts</code> | <code>crates/rocx-commands/src/keymap.rs:299</code> |
| <code>control key entropy failure: {0}</code> | <code>crates/rocx-control-key/src/lib.rs:34</code> |
| <code>control key I/O error: {0}</code> | <code>crates/rocx-control-key/src/lib.rs:31</code> |
| <code>control payload exceeds size limit</code> | <code>crates/rocx-contracts/src/errors.rs:83</code> |
| <code>control server failed: {0}</code> | <code>apps/rocx/src/control_bridge.rs:23</code> |
| <code>corrupt text offset</code> | <code>crates/rocx-store/src/errors.rs:61</code> |
| <code>corrupt version blob: {0}</code> | <code>crates/rocx-versioning/src/error.rs:27</code> |
| <code>corrupt version manifest: {0}</code> | <code>crates/rocx-versioning/src/error.rs:24</code> |
| <code>cycle detected: {0}</code> | <code>crates/rocx-review/src/error.rs:24</code> |
| <code>dangling internal relationship target</code> | <code>crates/rocx-store/src/errors.rs:26</code> |
| <code>destination android.graphics.Bitmap is null</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:141</code> |
| <code>destination buffer length {} is smaller than required {required_dst_len}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:58</code> |
| <code>destination stride {dst_stride} is smaller than minimum row bytes {min_dst_row_bytes}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:49</code> |
| <code>digital signatures are not supported</code> | <code>crates/rocx-contracts/src/errors.rs:10</code> |
| <code>disallowed control target host: {0}</code> | <code>crates/rocx-control-key/src/lib.rs:28</code> |
| <code>disallowed glyph or squiggle command in predecoded SVG</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:383</code> |
| <code>document `{}` exceeds content search cap</code> | <code>apps/rocx/src/document_library/scan_library_exclusions.rs:519</code><br><code>apps/rocx/src/document_library/scan_library_exclusions.rs:536</code> |
| <code>document is protected against edits</code> | <code>crates/rocx-contracts/src/errors.rs:36</code><br><code>crates/rocx-store/src/errors.rs:159</code> |
| <code>document protection ({0:?}) forbids this operation</code> | <code>crates/rocx-review/src/error.rs:12</code> |
| <code>download cancelled</code> | <code>apps/rocx/src/updater.rs:162</code> |
| <code>download exceeded size limit: {0}</code> | <code>apps/rocx/src/updater.rs:153</code> |
| <code>downloaded pack exceeded size limit: {0}</code> | <code>apps/rocx/src/pack_download.rs:33</code> |
| <code>drawing relationship is not an image</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:48</code> |
| <code>duplicate node id</code> | <code>crates/rocx-store/src/errors.rs:52</code> |
| <code>duplicate OPC part name</code> | <code>crates/rocx-store/src/errors.rs:14</code> |
| <code>duplicate relationship Id</code> | <code>crates/rocx-store/src/errors.rs:23</code> |
| <code>edition action is not supported in this build</code> | <code>crates/rocx-app-core/src/edition.rs:215</code> |
| <code>email must contain `@`</code> | <code>crates/rocx-store/src/ops/form_validation.rs:73</code> |
| <code>empty equation</code> | <code>apps/rocx/src/ui/dialogs/formatting_dialogs/equation_state.rs:171</code> |
| <code>empty template archive</code> | <code>apps/rocx/src/ui/template_previews.rs:321</code> |
| <code>encoded thumbnail PNG {} bytes exceeds {MAX_CACHED_THUMBNAIL_PNG_BYTES}</code> | <code>apps/rocx/src/ui/template_previews.rs:633</code> |
| <code>encoding error: {0}</code> | <code>crates/rocx-store/src/errors.rs:115</code> |
| <code>encrypted or password-protected documents are not supported</code> | <code>crates/rocx-contracts/src/errors.rs:7</code> |
| <code>EPUB error: {0}</code> | <code>crates/rocx-io/src/error.rs:39</code> |
| <code>exited with code {code}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:85</code> |
| <code>expected an integer value</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:102</code> |
| <code>expected repeat count in `{...}`</code> | <code>crates/rocx-store/src/ops/form_validation.rs:508</code> |
| <code>external image link cannot be extracted</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:51</code> |
| <code>failed reading tar header: {err}</code> | <code>apps/rocx/src/updater/download_verify.rs:578</code> |
| <code>failed reading tar payload: {err}</code> | <code>apps/rocx/src/updater/download_verify.rs:698</code> |
| <code>failed to apply OS confinement: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:50</code> |
| <code>failed to apply OS resource limits: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:53</code> |
| <code>failed to build print PDF: {0}</code> | <code>crates/rocx-print/src/lib.rs:57</code> |
| <code>failed to launch installer: {0}</code> | <code>apps/rocx/src/updater.rs:171</code> |
| <code>failed to launch new SDI window: {0}</code> | <code>apps/rocx/src/native_io.rs:484</code> |
| <code>failed to read package part `{part}`: {reason}</code> | <code>crates/rocx-paint-ir/src/lib.rs:62</code> |
| <code>failed to spawn confined worker: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:47</code> |
| <code>failed to submit print job to OS: {0}</code> | <code>crates/rocx-print/src/lib.rs:60</code> |
| <code>failed to terminate worker process: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:59</code> |
| <code>filesystem error: {0}</code> | <code>apps/rocx/src/updater.rs:165</code> |
| <code>filesystem I/O error: {0}</code> | <code>crates/rocx-install/src/error.rs:26</code> |
| <code>font not found: {0}</code> | <code>crates/rocx-fonts/src/lib.rs:71</code> |
| <code>font resource limit exceeded: {0}</code> | <code>crates/rocx-fonts/src/lib.rs:68</code> |
| <code>font shaping failed while painting: {0}</code> | <code>crates/rocx-paint-ir/src/lib.rs:80</code> |
| <code>FontData({} bytes)</code> | <code>crates/rocx-fonts/src/registry.rs:263</code> |
| <code>form value ({} bytes) exceeds {MAX_FORM_INPUT_BYTES} bytes</code> | <code>crates/rocx-store/src/ops/form_validation.rs:20</code> |
| <code>HTML error: {0}</code> | <code>crates/rocx-io/src/error.rs:36</code> |
| <code>HWPX error: {0}</code> | <code>crates/rocx-io/src/error.rs:48</code> |
| <code>I/O error: {0}</code> | <code>crates/rocx-api/src/error.rs:20</code><br><code>crates/rocx-store/src/errors.rs:93</code> |
| <code>I/O failed: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:38</code> |
| <code>image omitted because extract_media is false</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:63</code> |
| <code>image relationship not found</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:45</code> |
| <code>image resource limit exceeded: {0}</code> | <code>crates/rocx-paint-ir/src/lib.rs:56</code> |
| <code>integrity mismatch for `{url}`: expected SHA-256 {expected}, got {actual}</code> | <code>apps/rocx/src/pack_download.rs:36</code> |
| <code>integrity verification failed: {0}</code> | <code>apps/rocx/src/updater.rs:159</code> |
| <code>internal command error: {0}</code> | <code>crates/rocx-commands/src/error.rs:56</code> |
| <code>internal engine error</code> | <code>crates/rocx-contracts/src/errors.rs:92</code> |
| <code>internal error: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:56</code> |
| <code>invalid argument: {0}</code> | <code>crates/rocx-api/src/error.rs:23</code> |
| <code>invalid arguments: {0}</code> | <code>crates/rocx-store/src/errors.rs:118</code> |
| <code>invalid boolean `{other}` for `{key}`</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:697</code> |
| <code>invalid child node kind</code> | <code>crates/rocx-store/src/errors.rs:58</code> |
| <code>invalid CLI argument: {0}</code> | <code>apps/rocx/src/cli.rs:75</code><br><code>apps/rocx-cli/src/cli.rs:125</code><br><code>apps/rocx-installer/src/cli.rs:97</code> |
| <code>invalid compliance rule package: {0}</code> | <code>crates/rocx-proof/src/lib.rs:82</code> |
| <code>invalid control instance id: {0}</code> | <code>apps/rocx/src/control_bridge.rs:21</code> |
| <code>invalid control instance name: {0}</code> | <code>crates/rocx-control-key/src/lib.rs:25</code> |
| <code>invalid destination bitmap dimensions {dst_width}x{dst_height}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:21</code> |
| <code>invalid dimension: {0}</code> | <code>crates/rocx-contracts/src/errors.rs:13</code> |
| <code>invalid email address</code> | <code>crates/rocx-store/src/ops/form_validation.rs:70</code> |
| <code>invalid email domain</code> | <code>crates/rocx-store/src/ops/form_validation.rs:85</code> |
| <code>invalid email local part</code> | <code>crates/rocx-store/src/ops/form_validation.rs:82</code> |
| <code>invalid font data: {0}</code> | <code>crates/rocx-fonts/src/lib.rs:65</code> |
| <code>invalid Hunspell dictionary: {0}</code> | <code>crates/rocx-proof/src/lib.rs:79</code> |
| <code>invalid hyphenated postal / ZIP code</code> | <code>crates/rocx-store/src/ops/form_validation.rs:182</code> |
| <code>invalid identifier: {0}</code> | <code>crates/rocx-contracts/src/errors.rs:19</code> |
| <code>invalid image payload: {0}</code> | <code>apps/rocx/src/native_io.rs:476</code> |
| <code>invalid input: {0}</code> | <code>crates/rocx-io/src/error.rs:18</code> |
| <code>invalid input: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:14</code> |
| <code>invalid install configuration: {0}</code> | <code>crates/rocx-install/src/error.rs:11</code> |
| <code>invalid installer payload: {0}</code> | <code>crates/rocx-install/src/error.rs:20</code> |
| <code>invalid integer stepper bounds</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:93</code> |
| <code>Invalid JSON escape '\\$esc'</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:309</code> |
| <code>Invalid JSON float '$token'</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:337</code> |
| <code>Invalid JSON integer '$token'</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:341</code> |
| <code>invalid layout definition: {0}</code> | <code>crates/rocx-layout/src/lib.rs:137</code> |
| <code>invalid mail merge data: {0}</code> | <code>crates/rocx-store/src/mail_merge.rs:64</code> |
| <code>invalid numeric stepper bounds</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:45</code> |
| <code>invalid ODTTF GUID: {0}</code> | <code>crates/rocx-fonts/src/lib.rs:62</code> |
| <code>invalid OPC content type</code> | <code>crates/rocx-store/src/errors.rs:35</code> |
| <code>invalid OPC part name</code> | <code>crates/rocx-store/src/errors.rs:17</code> |
| <code>invalid OPC part name: {0}</code> | <code>crates/rocx-store/src/errors.rs:75</code> |
| <code>invalid OPC relationship</code> | <code>crates/rocx-store/src/errors.rs:20</code> |
| <code>invalid operation: {0}</code> | <code>crates/rocx-contracts/src/errors.rs:42</code><br><code>crates/rocx-store/src/errors.rs:186</code> |
| <code>invalid pack data: {0}</code> | <code>apps/rocx/src/pack_download.rs:46</code> |
| <code>invalid page dimensions in template</code> | <code>apps/rocx/src/ui/template_previews.rs:371</code> |
| <code>invalid parent node kind</code> | <code>crates/rocx-store/src/errors.rs:55</code> |
| <code>invalid phone number</code> | <code>crates/rocx-store/src/ops/form_validation.rs:145</code> |
| <code>invalid postal / ZIP code</code> | <code>crates/rocx-store/src/ops/form_validation.rs:196</code><br><code>crates/rocx-store/src/ops/form_validation.rs:214</code> |
| <code>invalid postal / ZIP code length</code> | <code>crates/rocx-store/src/ops/form_validation.rs:170</code> |
| <code>invalid predecoded SVG intrinsic dimensions {width_px}x{height_px} for {part_id}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:444</code> |
| <code>invalid print imposition: {0}</code> | <code>crates/rocx-print/src/lib.rs:54</code> |
| <code>invalid print page range: {0}</code> | <code>crates/rocx-print/src/lib.rs:45</code> |
| <code>invalid profile data: {0}</code> | <code>crates/rocx-app-core/src/profile.rs:30</code> |
| <code>invalid raster DPI ({dx}, {dy}) for {part_id}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:428</code> |
| <code>invalid raster image: {0}</code> | <code>crates/rocx-paint-ir/src/lib.rs:50</code> |
| <code>invalid recovery configuration: {0}</code> | <code>crates/rocx-recovery/src/error.rs:18</code> |
| <code>invalid recovery document id `{0}`</code> | <code>crates/rocx-recovery/src/error.rs:15</code> |
| <code>invalid render dimensions: {0}</code> | <code>crates/rocx-render/src/lib.rs:60</code> |
| <code>invalid review input: {0}</code> | <code>crates/rocx-review/src/error.rs:30</code> |
| <code>invalid sandbox limits: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:62</code> |
| <code>invalid source tile dimensions {}x{}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:15</code> |
| <code>invalid SVG dash interval {val}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:269</code> |
| <code>invalid SVG DrawImage opacity {opacity}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:334</code> |
| <code>invalid SVG gradient stop offset {}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:181</code> |
| <code>invalid SVG image: {0}</code> | <code>crates/rocx-paint-ir/src/lib.rs:59</code> |
| <code>invalid SVG layer opacity {opacity}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:365</code> |
| <code>invalid SVG miter_limit {}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:258</code> |
| <code>invalid SVG opacity {opacity}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:354</code> |
| <code>invalid SVG pattern opacity {opacity}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:245</code> |
| <code>invalid tar octal value `{text}`</code> | <code>apps/rocx/src/updater/download_verify.rs:620</code> |
| <code>invalid template thumbnail dimensions {target_w_px}x{target_h_px}</code> | <code>apps/rocx/src/ui/template_previews.rs:317</code> |
| <code>invalid tile dimensions {width_px}x{height_px}</code> | <code>crates/rocx-app-core/src/tile_cache.rs:46</code> |
| <code>invalid transaction arguments: {0}</code> | <code>crates/rocx-store/src/errors.rs:183</code> |
| <code>Invalid unicode escape</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:355</code> |
| <code>Invalid unicode escape '\\u$hex'</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:305</code> |
| <code>invalid update metadata: {0}</code> | <code>apps/rocx/src/updater.rs:156</code> |
| <code>invalid value for `{flag}`: {reason}</code> | <code>apps/rocx/src/cli.rs:81</code><br><code>apps/rocx-cli/src/cli.rs:131</code><br><code>apps/rocx-installer/src/cli.rs:103</code> |
| <code>invalid version doc key `{0}`</code> | <code>crates/rocx-versioning/src/error.rs:9</code> |
| <code>invalid version id `{0}`</code> | <code>crates/rocx-versioning/src/error.rs:12</code> |
| <code>invalid version label: {0}</code> | <code>crates/rocx-versioning/src/error.rs:15</code> |
| <code>invalid XML 1.0 character in text: {0}</code> | <code>crates/rocx-store/src/errors.rs:78</code> |
| <code>invalid XML value: {0}</code> | <code>crates/rocx-store/src/xpath.rs:46</code> |
| <code>invalid XPath expression: {0}</code> | <code>crates/rocx-store/src/xpath.rs:40</code> |
| <code>inverted `{m,n}` quantifier</code> | <code>crates/rocx-store/src/ops/form_validation.rs:484</code> |
| <code>inverted character range in regex</code> | <code>crates/rocx-store/src/ops/form_validation.rs:398</code> |
| <code>isolated sandbox encountered an internal error (status=$statusCode)</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:210</code> |
| <code>isolated sandbox encountered IPC I/O failure (status=$statusCode)</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:208</code> |
| <code>isolated sandbox rejected request as invalid argument (status=$statusCode)</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:200</code> |
| <code>isolated sandbox returned unexpected status=$statusCode</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:212</code> |
| <code>isolated sandbox SharedMemory request timed out after ${effectiveTimeoutMs}ms</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:578</code> |
| <code>isolated sandbox timed out after ${effectiveTimeoutMs}ms</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:492</code> |
| <code>isolated sandbox timed out connecting after ${effectiveTimeoutMs}ms</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:350</code> |
| <code>isolated sandbox worker failed while decoding frame (status=$statusCode)</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/sandbox/AndroidSandboxTransportImpl.kt:206</code> |
| <code>LanguageTool request failed: {0}</code> | <code>crates/rocx-proof/src/lib.rs:88</code> |
| <code>LaTeX syntax error at offset {}: {}</code> | <code>crates/rocx-store/src/latex_omml.rs:35</code> |
| <code>layout resource limit exceeded: {0}</code> | <code>crates/rocx-layout/src/lib.rs:134</code> |
| <code>license `edition` field must be a string</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:545</code> |
| <code>license artifact must be a JSON object</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:530</code> |
| <code>license contains disallowed path traversal sequence</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:647</code> |
| <code>license contains null byte</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:644</code> |
| <code>license edition `{ed_str}` is not valid for Rocx Pro</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:550</code> |
| <code>license envelope `payload` must be a JSON string or object</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:627</code> |
| <code>license envelope `payload` must not be empty</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:590</code> |
| <code>license import is not supported in this build</code> | <code>crates/rocx-app-core/src/edition.rs:157</code><br><code>crates/rocx-app-core/src/edition.rs:167</code> |
| <code>license JSON object must not be empty</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:533</code> |
| <code>license payload contains null bytes</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:523</code> |
| <code>license payload exceeds {MAX_LICENSE_BYTES} byte limit</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:519</code> |
| <code>license payload must not be empty</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:515</code> |
| <code>Linked subdocument file not found: {}</code> | <code>apps/rocx/src/native_io/execute.rs:827</code> |
| <code>Linked subdocument path is empty.</code> | <code>apps/rocx/src/native_io/execute.rs:757</code> |
| <code>Linked subdocument target is not a file: {}</code> | <code>apps/rocx/src/native_io/execute.rs:833</code> |
| <code>mail merge limit exceeded: {0}</code> | <code>crates/rocx-store/src/mail_merge.rs:61</code> |
| <code>mail merge package error: {0}</code> | <code>crates/rocx-store/src/mail_merge.rs:67</code> |
| <code>malformed `{m,n}` quantifier</code> | <code>crates/rocx-store/src/ops/form_validation.rs:489</code> |
| <code>malformed XML part</code> | <code>crates/rocx-store/src/errors.rs:32</code> |
| <code>manifest serialization error: {0}</code> | <code>crates/rocx-install/src/error.rs:29</code> |
| <code>markdown error: {0}</code> | <code>crates/rocx-io/src/error.rs:24</code> |
| <code>maximum custom shortcuts limit ({MAX_CUSTOM_SHORTCUTS}) reached</code> | <code>crates/rocx-commands/src/keymap.rs:416</code><br><code>crates/rocx-commands/src/keymap.rs:437</code> |
| <code>metadata byte_len {} outside 1..={snap_cap}</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:160</code> |
| <code>metadata file size {} exceeds MAX_META_JSON_BYTES {MAX_META_JSON_BYTES}</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:107</code> |
| <code>metadata generation {} does not match filename generation {expected_gen}</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:154</code> |
| <code>metadata sha256_hex is malformed</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:165</code> |
| <code>missing [Content_Types].xml</code> | <code>crates/rocx-store/src/errors.rs:8</code> |
| <code>missing main document part</code> | <code>crates/rocx-store/src/errors.rs:11</code> |
| <code>missing owner part for relationships file</code> | <code>crates/rocx-store/src/errors.rs:29</code> |
| <code>missing part root node</code> | <code>crates/rocx-store/src/errors.rs:43</code> |
| <code>missing required OPC part: {0}</code> | <code>crates/rocx-store/src/errors.rs:96</code> |
| <code>missing value for `{0}`</code> | <code>apps/rocx-installer/src/cli.rs:100</code> |
| <code>missing value for CLI flag `{0}`</code> | <code>apps/rocx/src/cli.rs:78</code><br><code>apps/rocx-cli/src/cli.rs:128</code> |
| <code>multiple live control instances found in `{}` ({}); specify instance_id</code> | <code>crates/rocx-api/src/error.rs:36</code> |
| <code>network request failed: {0}</code> | <code>apps/rocx/src/pack_download.rs:30</code><br><code>apps/rocx/src/updater.rs:150</code> |
| <code>no live control instance found in `{}`</code> | <code>crates/rocx-api/src/error.rs:29</code> |
| <code>nodes are not adjacent siblings</code> | <code>crates/rocx-contracts/src/errors.rs:33</code><br><code>crates/rocx-store/src/errors.rs:153</code> |
| <code>non-finite stepper result</code> | <code>apps/rocx/src/ui/dialogs/steppers_previews/step.rs:54</code> |
| <code>numeric postal / ZIP code must be 4 to 6 digits</code> | <code>crates/rocx-store/src/ops/form_validation.rs:203</code> |
| <code>ODT error: {0}</code> | <code>crates/rocx-io/src/error.rs:27</code> |
| <code>offset out of bounds</code> | <code>crates/rocx-contracts/src/errors.rs:39</code><br><code>crates/rocx-store/src/errors.rs:180</code> |
| <code>operation cancelled</code> | <code>crates/rocx-io/src/error.rs:15</code> |
| <code>orphan node in tree index</code> | <code>crates/rocx-store/src/errors.rs:46</code> |
| <code>OS clipboard unavailable: {0}</code> | <code>apps/rocx/src/native_io.rs:472</code> |
| <code>output_path contains invalid path segment</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:742</code> |
| <code>output_path must be a relative filename inside compliance directory</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:735</code> |
| <code>package invariant violation ({code}): {message}</code> | <code>crates/rocx-store/src/errors.rs:99</code> |
| <code>package invariant violation: {0}</code> | <code>crates/rocx-store/src/errors.rs:192</code> |
| <code>parent/child link mismatch</code> | <code>crates/rocx-store/src/errors.rs:49</code> |
| <code>passphrase contains null bytes</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:304</code> |
| <code>path blocked by sandbox policy: {0}</code> | <code>apps/rocx/src/native_io.rs:478</code> |
| <code>path sandbox violation: {0}</code> | <code>crates/rocx-commands/src/error.rs:47</code> |
| <code>payload exceeds size limit: {0}</code> | <code>crates/rocx-commands/src/error.rs:50</code> |
| <code>PDF export error: {0}</code> | <code>crates/rocx-io/src/error.rs:51</code> |
| <code>PDF import error: {0}</code> | <code>crates/rocx-io/src/error.rs:54</code> |
| <code>PEM certificate must contain BEGIN/END CERTIFICATE markers</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:720</code> |
| <code>permission denied: {0}</code> | <code>crates/rocx-install/src/error.rs:23</code> |
| <code>phone number contains invalid characters</code> | <code>crates/rocx-store/src/ops/form_validation.rs:156</code> |
| <code>phone number must contain between 7 and 15 digits</code> | <code>crates/rocx-store/src/ops/form_validation.rs:163</code> |
| <code>pixel buffer length {actual} does not match expected {expected}</code> | <code>crates/rocx-app-core/src/tile_cache.rs:54</code> |
| <code>plain text error: {0}</code> | <code>crates/rocx-io/src/error.rs:33</code> |
| <code>platform integration error: {0}</code> | <code>crates/rocx-install/src/error.rs:32</code> |
| <code>policy blocked: audit summary is disabled by session policy</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:428</code> |
| <code>policy blocked: document protection is disabled by session policy</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:296</code> |
| <code>policy blocked: PDF export is disabled by session policy ({action_id})</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:227</code> |
| <code>policy blocked: X.509 signing is disabled by session policy</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:364</code> |
| <code>policy blocked: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:20</code> |
| <code>predecoded SVG command count {} exceeds {MAX_SVG_COMMANDS}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:392</code> |
| <code>predecoded SVG state depth exceeded {MAX_SVG_STATE_DEPTH}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:283</code> |
| <code>print copy count {0} exceeds maximum ({MAX_COPIES})</code> | <code>crates/rocx-print/src/lib.rs:51</code> |
| <code>print job page count {0} exceeds maximum ({MAX_PRINT_PAGES})</code> | <code>crates/rocx-print/src/lib.rs:48</code> |
| <code>printable character shortcuts require Ctrl, Alt, or Cmd/Meta</code> | <code>crates/rocx-commands/src/keymap.rs:302</code> |
| <code>private key material must not be supplied in certificate_pem</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:714</code> |
| <code>profile I/O error: {0}</code> | <code>crates/rocx-app-core/src/profile.rs:27</code> |
| <code>proofing resource limit exceeded: {0}</code> | <code>crates/rocx-proof/src/lib.rs:85</code> |
| <code>quantifier count exceeds {MAX_REPEAT_COUNT}</code> | <code>crates/rocx-store/src/ops/form_validation.rs:504</code> |
| <code>raster image dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:149</code> |
| <code>raster image limit exceeded: {0}</code> | <code>crates/rocx-render/src/lib.rs:73</code> |
| <code>raster image must have non-zero dimensions</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:145</code> |
| <code>raster pixel count {pixels} exceeds {MAX_RASTER_PIXELS}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:156</code> |
| <code>raster RGBA8 length {} != expected {expected}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:165</code> |
| <code>recoverable draft not found for document `{0}`</code> | <code>crates/rocx-recovery/src/error.rs:27</code> |
| <code>recovery background worker has stopped</code> | <code>crates/rocx-recovery/src/error.rs:39</code> |
| <code>recovery document `{0}` is locked by another active session</code> | <code>crates/rocx-recovery/src/error.rs:21</code> |
| <code>recovery document `{0}` is not registered</code> | <code>crates/rocx-recovery/src/error.rs:36</code> |
| <code>recovery failed: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:50</code> |
| <code>recovery I/O error: {0}</code> | <code>crates/rocx-recovery/src/error.rs:42</code> |
| <code>recovery limit exceeded: {0}</code> | <code>crates/rocx-recovery/src/error.rs:24</code> |
| <code>recovery metadata JSON error: {0}</code> | <code>crates/rocx-recovery/src/error.rs:45</code> |
| <code>recovery path blocked by sandbox policy: {0}</code> | <code>apps/rocx/src/recovery_bridge.rs:83</code> |
| <code>recovery store error: {0}</code> | <code>apps/rocx/src/recovery_bridge.rs:79</code> |
| <code>recovery verification failed for document `{0}`: {1}</code> | <code>crates/rocx-recovery/src/error.rs:30</code> |
| <code>referenced image part missing from package</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:67</code> |
| <code>regex complexity exceeds NFA state limit</code> | <code>crates/rocx-store/src/ops/form_validation.rs:549</code> |
| <code>regex nesting depth exceeds limit</code> | <code>crates/rocx-store/src/ops/form_validation.rs:283</code> |
| <code>regex pattern length out of range</code> | <code>crates/rocx-store/src/ops/form_validation.rs:675</code> |
| <code>rejected external relationship `{rel_id}` in `{part}` pointing to `{target}`</code> | <code>crates/rocx-paint-ir/src/lib.rs:70</code> |
| <code>render failed: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:44</code> |
| <code>resource limit exceeded: {0}</code> | <code>crates/rocx-contracts/src/errors.rs:22</code><br><code>crates/rocx-io/src/error.rs:21</code> |
| <code>review resource limit exceeded: {0}</code> | <code>crates/rocx-review/src/error.rs:27</code> |
| <code>revision mismatch</code> | <code>crates/rocx-store/src/errors.rs:64</code> |
| <code>revision not found: {0}</code> | <code>crates/rocx-review/src/error.rs:18</code> |
| <code>RTF error: {0}</code> | <code>crates/rocx-io/src/error.rs:30</code> |
| <code>running Rocx processes must be closed before continuing: {0}</code> | <code>crates/rocx-install/src/error.rs:17</code> |
| <code>sandbox failed: {detail}</code> | <code>crates/rocx-android-ffi/src/error.rs:26</code> |
| <code>sandbox I/O error: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:65</code> |
| <code>sandboxed document load failed ({kind:?}, tier={tier:?}): {detail}</code> | <code>crates/rocx-sandbox/src/error.rs:29</code> |
| <code>sandboxed document load failed: {}</code> | <code>apps/rocx/src/native_io.rs:482</code> |
| <code>script error: {0}</code> | <code>crates/rocx-api/src/error.rs:26</code> |
| <code>security violation: {0}</code> | <code>crates/rocx-contracts/src/errors.rs:16</code> |
| <code>select a numbering list or choose Preset</code> | <code>apps/rocx/src/ui/dialogs/style_format_editors/append.rs:544</code> |
| <code>session restore error: {0}</code> | <code>apps/rocx/src/recovery_bridge.rs:81</code> |
| <code>snapshot byte length {} does not match metadata byte_len {}</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:125</code> |
| <code>snapshot file size {} exceeds limit {snap_cap}</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:119</code> |
| <code>snapshot read length mismatch</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:133</code> |
| <code>snapshot SHA-256 checksum mismatch</code> | <code>crates/rocx-recovery/src/store/scan_doc_dir.rs:138</code> |
| <code>Space shortcut requires Ctrl, Alt, or Cmd/Meta</code> | <code>crates/rocx-commands/src/keymap.rs:305</code> |
| <code>SVG coordinate {v} outside finite bounds</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:93</code> |
| <code>SVG custom dash count {} exceeds {MAX_CUSTOM_DASH_ELEMENTS}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:263</code> |
| <code>SVG gradient stop count {} must be in 1..={MAX_BRUSH_STOPS}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:175</code> |
| <code>SVG layer blur_radius_pt {blur_radius_pt} exceeds {MAX_LAYER_BLUR_RADIUS_PT}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:372</code> |
| <code>SVG pattern tile dimensions {tile_width_pt}x{tile_height_pt} exceed cap</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:241</code> |
| <code>SVG radial gradient radius out of bounds</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:220</code> |
| <code>SVG stroke width {width_pt} out of bounds</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:139</code> |
| <code>symbolic links are not permitted for template preview `{}`</code> | <code>apps/rocx/src/ui/template_previews.rs:226</code><br><code>apps/rocx/src/ui/template_previews.rs:237</code> |
| <code>table cell selection is not rectangular</code> | <code>crates/rocx-store/src/errors.rs:165</code> |
| <code>tar archive exceeds {MAX_TAR_ENTRIES} entries</code> | <code>apps/rocx/src/updater/download_verify.rs:543</code> |
| <code>target node not found</code> | <code>crates/rocx-contracts/src/errors.rs:30</code><br><code>crates/rocx-store/src/errors.rs:150</code> |
| <code>template `{}` exceeds {MAX_TEMPLATE_PREVIEW_BYTES} byte preview cap</code> | <code>apps/rocx/src/ui/template_previews.rs:250</code><br><code>apps/rocx/src/ui/template_previews.rs:298</code> |
| <code>template archive exceeds {MAX_TEMPLATE_PREVIEW_BYTES} byte cap</code> | <code>apps/rocx/src/ui/template_previews.rs:325</code> |
| <code>template contains no laid-out pages</code> | <code>apps/rocx/src/ui/template_previews.rs:349</code> |
| <code>template preview target `{}` is not a regular file</code> | <code>apps/rocx/src/ui/template_previews.rs:243</code> |
| <code>terminated by signal {sig}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:86</code> |
| <code>this field is required</code> | <code>crates/rocx-store/src/ops/form_validation.rs:28</code> |
| <code>thumbnail cache path `{}` is not a directory</code> | <code>apps/rocx/src/ui/template_previews.rs:474</code> |
| <code>thumbnail pixel buffer length {} does not match {expected_len}</code> | <code>apps/rocx/src/ui/template_previews.rs:615</code> |
| <code>tile budget exceeded for {width_px}x{height_px} (max {max_pixels} pixels)</code> | <code>crates/rocx-render/src/lib.rs:63</code> |
| <code>tile pixel length {} does not match expected {expected_src_len}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:39</code> |
| <code>tile {}x{} exceeds bitmap bounds {dst_width}x{dst_height}</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:26</code> |
| <code>tracked changes editing is not supported in Phase 1</code> | <code>crates/rocx-contracts/src/errors.rs:45</code><br><code>crates/rocx-store/src/errors.rs:177</code> |
| <code>tree invariant violation ({code}): {message}</code> | <code>crates/rocx-store/src/errors.rs:107</code> |
| <code>tree invariant violation: {0}</code> | <code>crates/rocx-store/src/errors.rs:189</code> |
| <code>unauthorized command request: {0}</code> | <code>crates/rocx-commands/src/error.rs:53</code> |
| <code>unauthorized control request</code> | <code>crates/rocx-contracts/src/errors.rs:77</code> |
| <code>unbalanced SVG pop for {expected:?}</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:295</code> |
| <code>unclosed `(` in regex</code> | <code>crates/rocx-store/src/ops/form_validation.rs:335</code> |
| <code>unclosed `[` in regex</code> | <code>crates/rocx-store/src/ops/form_validation.rs:405</code> |
| <code>unclosed `{m,n}` quantifier</code> | <code>crates/rocx-store/src/ops/form_validation.rs:481</code> |
| <code>unclosed parenthesis in phone number</code> | <code>crates/rocx-store/src/ops/form_validation.rs:160</code> |
| <code>unclosed {} push/pop scope(s) in predecoded SVG</code> | <code>crates/rocx-sandbox/src/embedded/validate.rs:402</code> |
| <code>undeclared XPath namespace prefix `{0}`</code> | <code>crates/rocx-store/src/xpath.rs:43</code> |
| <code>Unexpected JSON char `$ch` at $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/a11y/DocumentAccessibilityDelegate.kt:249</code> |
| <code>Unexpected JSON character '$ch' at $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/panes/SidePaneHost.kt:277</code> |
| <code>Unexpected JSON token '$ch' at index $pos</code> | <code>apps/rocx-android/app/src/main/kotlin/dev/rocx/input/SelectionOverlay.kt:234</code> |
| <code>unexpected quantifier `{ch}`</code> | <code>crates/rocx-store/src/ops/form_validation.rs:324</code> |
| <code>unexpected thumbnail cache dimensions {}x{}</code> | <code>apps/rocx/src/ui/template_previews.rs:606</code> |
| <code>unexpected trailing `)` in regex</code> | <code>crates/rocx-store/src/ops/form_validation.rs:680</code> |
| <code>unexpected {} trailing bytes after worker request frame</code> | <code>crates/rocx-android-ffi/src/sandbox_bridge.rs:133</code> |
| <code>unknown command</code> | <code>crates/rocx-contracts/src/errors.rs:86</code> |
| <code>unknown command: {0}</code> | <code>crates/rocx-commands/src/error.rs:20</code> |
| <code>unknown Pro UI action `{other}`</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:158</code> |
| <code>unresolved internal image target</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:54</code> |
| <code>unsafe install path: {0}</code> | <code>crates/rocx-install/src/error.rs:14</code> |
| <code>unsafe profile path `{}`: {reason}</code> | <code>crates/rocx-app-core/src/profile.rs:33</code> |
| <code>unsafe recovery path `{0}`: {1}</code> | <code>crates/rocx-recovery/src/error.rs:33</code> |
| <code>unsafe versioning path: {0}</code> | <code>crates/rocx-versioning/src/error.rs:36</code> |
| <code>unsupported AndroidBitmap format {} (expected RGBA_8888={ANDROID_BITMAP_FORMAT_RGBA_8888})</code> | <code>crates/rocx-android-ffi/src/bitmap_jni.rs:152</code> |
| <code>unsupported digest algorithm `{alg}`</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:379</code> |
| <code>unsupported document format or extension `{token}`</code> | <code>crates/rocx-install/src/catalog.rs:482</code> |
| <code>unsupported format: {0}</code> | <code>crates/rocx-io/src/error.rs:12</code> |
| <code>unsupported image format: {0}</code> | <code>crates/rocx-paint-ir/src/lib.rs:53</code> |
| <code>unsupported mc:MustUnderstand namespace `{namespace}` (prefix `{prefix}`) in part `{part}`</code> | <code>crates/rocx-store/src/errors.rs:122</code> |
| <code>unsupported non-raster/non-SVG image format</code> | <code>crates/rocx-io/src/markdown_export/media_registry.rs:70</code> |
| <code>unsupported sandboxing platform: {0}</code> | <code>crates/rocx-os-sandbox/src/lib.rs:56</code> |
| <code>unsupported tar entry kind `{typeflag}`</code> | <code>apps/rocx/src/updater/download_verify.rs:556</code> |
| <code>untrusted pack URL: {0}</code> | <code>apps/rocx/src/pack_download.rs:27</code> |
| <code>untrusted update URL: {0}</code> | <code>apps/rocx/src/updater.rs:147</code> |
| <code>UTF-16 offset splits a surrogate pair</code> | <code>crates/rocx-store/src/errors.rs:156</code> |
| <code>value must be finite</code> | <code>crates/rocx-store/src/ops/form_validation.rs:223</code> |
| <code>value {val} must be &lt;= {hi}</code> | <code>crates/rocx-store/src/ops/form_validation.rs:233</code> |
| <code>value {val} must be &gt;= {lo}</code> | <code>crates/rocx-store/src/ops/form_validation.rs:228</code> |
| <code>version lock held for document `{0}`</code> | <code>crates/rocx-versioning/src/error.rs:18</code> |
| <code>version not found: {0}</code> | <code>crates/rocx-versioning/src/error.rs:21</code> |
| <code>version storage quota exceeded: {0}</code> | <code>crates/rocx-versioning/src/error.rs:30</code> |
| <code>versioning I/O error: {0}</code> | <code>crates/rocx-versioning/src/error.rs:42</code> |
| <code>versioning resource limit exceeded: {0}</code> | <code>crates/rocx-versioning/src/error.rs:33</code> |
| <code>WordPerfect error: {0}</code> | <code>crates/rocx-io/src/error.rs:45</code> |
| <code>worker request frame {} bytes exceeds maximum {MAX_WORKER_IPC_BYTES}</code> | <code>crates/rocx-android-ffi/src/sandbox_bridge.rs:114</code> |
| <code>XML DOCTYPE / DTD declarations are forbidden</code> | <code>crates/rocx-store/src/errors.rs:84</code> |
| <code>XML entity declarations and custom entity references are forbidden</code> | <code>crates/rocx-store/src/errors.rs:87</code> |
| <code>XML error: {0}</code> | <code>crates/rocx-store/src/errors.rs:81</code> |
| <code>XPath evaluation exceeded visit budget of {MAX_XPATH_VISITED_NODES} nodes</code> | <code>crates/rocx-store/src/xpath.rs:37</code> |
| <code>XPath expression exceeds bounds: {0}</code> | <code>crates/rocx-store/src/xpath.rs:34</code> |
| <code>ZIP archive error: {0}</code> | <code>crates/rocx-store/src/errors.rs:90</code> |
| <code>{field} contains disallowed control characters</code> | <code>crates/rocx-android-ffi/src/edition_bridge/pro_impl.rs:703</code> |
