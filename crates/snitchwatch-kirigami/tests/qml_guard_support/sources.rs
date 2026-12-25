//! The shipped QML and source text the honest-UI guards scan, shared by every guard file.

pub const BLOCKLISTS_PAGE: &str = include_str!("../../qml/BlocklistsPage.qml");
pub const PROFILES_PAGE: &str = include_str!("../../qml/ProfilesPage.qml");
pub const RECOMMENDED_PAGE: &str = include_str!("../../qml/RecommendedRulesPage.qml");
pub const RULES_PAGE: &str = concat!(
    include_str!("../../qml/RulesPage.qml"),
    "\n",
    include_str!("../../qml/RulesInspectorSheet.qml"),
    "\n",
    include_str!("../../qml/RuleRowNotes.qml"),
);
pub const SIMULATOR_SHEET: &str = include_str!("../../qml/RuleSimulatorSheet.qml");
pub const IMPORT_SHEET: &str = include_str!("../../qml/RulesImportSheet.qml");
pub const EDITOR_SHEET: &str = include_str!("../../qml/RuleEditorSheet.qml");
pub const PENDING_SHEET: &str = include_str!("../../qml/PendingDecisionSheet.qml");
pub const MAKE_RULE_SHEET: &str = include_str!("../../qml/MakeRuleSheet.qml");
pub const MAKE_RULE_OUTCOMES: &str = include_str!("../../qml/MakeRuleOutcomes.qml");
pub const MAKE_RULE_CONTROLLER_RS: &str = include_str!("../../src/make_rule_controller.rs");
/// The Connections page and the components split out of it (monitor-tree step
/// 1): guards that used to scan the single page file scan the union, so moving
/// code between these files never silently drops a check.
pub const CONNECTIONS_PAGE: &str = concat!(
    include_str!("../../qml/InlineVerdicts.qml"),
    "\n",
    include_str!("../../qml/ConnectionActions.qml"),
    "\n",
    include_str!("../../qml/ClipboardCopy.qml"),
    "\n",
    include_str!("../../qml/ConnectionDetailsCopy.qml"),
    "\n",
    include_str!("../../qml/ConnectionExplanation.qml"),
    "\n",
    include_str!("../../qml/RuleScopePreview.qml"),
    "\n",
    include_str!("../../qml/ConnectionsPage.qml"),
    "\n",
    include_str!("../../qml/ConnectionRow.qml"),
    "\n",
    include_str!("../../qml/FitGrid.qml"),
    "\n",
    include_str!("../../qml/RowAnswers.qml"),
    "\n",
    include_str!("../../qml/HeaderTitle.qml"),
    "\n",
    include_str!("../../qml/VerdictButton.qml"),
    "\n",
    include_str!("../../qml/ConnectionsHeader.qml"),
    "\n",
    include_str!("../../qml/ConnectionsFilterBar.qml"),
    "\n",
    include_str!("../../qml/ConnectionsFilterChips.qml"),
    "\n",
    include_str!("../../qml/ConnectionsPivotBar.qml"),
    "\n",
    include_str!("../../qml/ConnectionsTopBar.qml"),
    "\n",
    include_str!("../../qml/InspectorState.qml"),
    "\n",
    include_str!("../../qml/HoverTip.qml"),
    "\n",
    include_str!("../../qml/ProgramLabel.qml"),
    "\n",
    include_str!("../../qml/GroupVerdictCounts.qml"),
    "\n",
    include_str!("../../qml/GroupPendingBadge.qml"),
    "\n",
    include_str!("../../qml/BackgroundGroupBar.qml"),
    "\n",
    include_str!("../../qml/InspectorPanel.qml"),
    "\n",
    include_str!("../../qml/ConnectionDetailPage.qml"),
    "\n",
    include_str!("../../qml/ConnectionList.qml"),
    "\n",
    include_str!("../../qml/RuleButton.qml"),
    "\n",
    include_str!("../../qml/LevelRuleActions.qml"),
    "\n",
    include_str!("../../qml/MapBand.qml"),
    "\n",
    include_str!("../../qml/MapView.qml"),
    "\n",
    include_str!("../../qml/MapHierarchy.qml"),
    "\n",
    include_str!("../../qml/MapDrilldown.qml"),
    "\n",
    include_str!("../../qml/MapFocus.qml"),
    "\n",
    include_str!("../../qml/MapDestinationsPopup.qml"),
    "\n",
    include_str!("../../qml/MapCamera.qml"),
    "\n",
    include_str!("../../qml/MapNavigation.qml"),
    "\n",
    include_str!("../../qml/MapMarker.qml"),
    "\n",
    include_str!("../../qml/MonitorPane.qml"),
);
pub const MAIN_QML: &str = include_str!("../../qml/main.qml");
pub const SIZED_SHEET: &str = include_str!("../../qml/SizedOverlaySheet.qml");

/// Every QML file the shell ships, for the guards that must hold everywhere
/// (checked against the directory by `all_qml_files_are_covered`).
pub const ALL_QML: &[(&str, &str)] = &[
    ("HistoryPage.qml", include_str!("../../qml/HistoryPage.qml")),
    ("HistoryScopedControls.qml", include_str!("../../qml/HistoryScopedControls.qml")),
    ("ChangesPage.qml", include_str!("../../qml/ChangesPage.qml")),
    ("ActivityDigest.qml", include_str!("../../qml/ActivityDigest.qml")),
    ("ProcessDetailsSection.qml", include_str!("../../qml/ProcessDetailsSection.qml")),
    ("ProcessDetailsSelection.qml", include_str!("../../qml/ProcessDetailsSelection.qml")),
    ("ProcessDetailsSettings.qml", include_str!("../../qml/ProcessDetailsSettings.qml")),
    ("ProcessDetailsSession.qml", include_str!("../../qml/ProcessDetailsSession.qml")),
    ("BridgeRequests.qml", include_str!("../../qml/BridgeRequests.qml")),
    (
        "ThreatFeedsPage.qml",
        include_str!("../../qml/ThreatFeedsPage.qml"),
    ),
    (
        "HistoryRuleEvidence.qml",
        include_str!("../../qml/HistoryRuleEvidence.qml"),
    ),
    (
        "SavedHistorySearches.qml",
        include_str!("../../qml/SavedHistorySearches.qml"),
    ),
    (
        "HistorySearchBar.qml",
        include_str!("../../qml/HistorySearchBar.qml"),
    ),
    (
        "HistoryRangeBar.qml",
        include_str!("../../qml/HistoryRangeBar.qml"),
    ),
    (
        "ClipboardCopy.qml",
        include_str!("../../qml/ClipboardCopy.qml"),
    ),
    (
        "ConnectionDetailsCopy.qml",
        include_str!("../../qml/ConnectionDetailsCopy.qml"),
    ),
    (
        "ConnectionExplanation.qml",
        include_str!("../../qml/ConnectionExplanation.qml"),
    ),
    (
        "RuleScopePreview.qml",
        include_str!("../../qml/RuleScopePreview.qml"),
    ),
    ("AboutPage.qml", include_str!("../../qml/AboutPage.qml")),
    (
        "GlobalDrawer.qml",
        include_str!("../../qml/GlobalDrawer.qml"),
    ),
    (
        "SelectableText.qml",
        include_str!("../../qml/SelectableText.qml"),
    ),
    ("RowCopyMenu.qml", include_str!("../../qml/RowCopyMenu.qml")),
    (
        "RuleRowNotes.qml",
        include_str!("../../qml/RuleRowNotes.qml"),
    ),
    (
        "SelectionRegistry.qml",
        include_str!("../../qml/SelectionRegistry.qml"),
    ),
    (
        "GuardedMenuItem.qml",
        include_str!("../../qml/GuardedMenuItem.qml"),
    ),
    ("AlertHost.qml", include_str!("../../qml/AlertHost.qml")),
    (
        "GamingModeDialog.qml",
        include_str!("../../qml/GamingModeDialog.qml"),
    ),
    ("AlertWindow.qml", include_str!("../../qml/AlertWindow.qml")),
    (
        "AnalysisExportSheet.qml",
        include_str!("../../qml/AnalysisExportSheet.qml"),
    ),
    (
        "SupportBundleSheet.qml",
        include_str!("../../qml/SupportBundleSheet.qml"),
    ),
    (
        "ConnectionActions.qml",
        include_str!("../../qml/ConnectionActions.qml"),
    ),
    ("Durations.qml", include_str!("../../qml/Durations.qml")),
    (
        "ScreenshotRunner.qml",
        include_str!("../../qml/ScreenshotRunner.qml"),
    ),
    (
        "SegmentedChoice.qml",
        include_str!("../../qml/SegmentedChoice.qml"),
    ),
    (
        "SilentModeChoice.qml",
        include_str!("../../qml/SilentModeChoice.qml"),
    ),
    (
        "SilentModePage.qml",
        include_str!("../../qml/SilentModePage.qml"),
    ),
    ("SilentModes.qml", include_str!("../../qml/SilentModes.qml")),
    ("BlocklistsPage.qml", BLOCKLISTS_PAGE),
    (
        "ConnectionsPage.qml",
        include_str!("../../qml/ConnectionsPage.qml"),
    ),
    (
        "ConnectionRow.qml",
        include_str!("../../qml/ConnectionRow.qml"),
    ),
    ("FitGrid.qml", include_str!("../../qml/FitGrid.qml")),
    ("RowAnswers.qml", include_str!("../../qml/RowAnswers.qml")),
    ("HeaderTitle.qml", include_str!("../../qml/HeaderTitle.qml")),
    (
        "ConnectionsHeader.qml",
        include_str!("../../qml/ConnectionsHeader.qml"),
    ),
    (
        "ConnectionsFilterBar.qml",
        include_str!("../../qml/ConnectionsFilterBar.qml"),
    ),
    (
        "ConnectionsFilterChips.qml",
        include_str!("../../qml/ConnectionsFilterChips.qml"),
    ),
    (
        "ConnectionsPivotBar.qml",
        include_str!("../../qml/ConnectionsPivotBar.qml"),
    ),
    (
        "ConnectionsTopBar.qml",
        include_str!("../../qml/ConnectionsTopBar.qml"),
    ),
    (
        "InspectorState.qml",
        include_str!("../../qml/InspectorState.qml"),
    ),
    (
        "IpResearchDialog.qml",
        include_str!("../../qml/IpResearchDialog.qml"),
    ),
    (
        "IpResearchSettings.qml",
        include_str!("../../qml/IpResearchSettings.qml"),
    ),
    (
        "LearningBanner.qml",
        include_str!("../../qml/LearningBanner.qml"),
    ),
    (
        "LearningLimitsList.qml",
        include_str!("../../qml/LearningLimitsList.qml"),
    ),
    (
        "LearningProgressList.qml",
        include_str!("../../qml/LearningProgressList.qml"),
    ),
    (
        "LearningReviewPage.qml",
        include_str!("../../qml/LearningReviewPage.qml"),
    ),
    (
        "LearningReviewRow.qml",
        include_str!("../../qml/LearningReviewRow.qml"),
    ),
    (
        "LearningStartPanel.qml",
        include_str!("../../qml/LearningStartPanel.qml"),
    ),
    (
        "LearningSummaryDialog.qml",
        include_str!("../../qml/LearningSummaryDialog.qml"),
    ),
    ("HoverTip.qml", include_str!("../../qml/HoverTip.qml")),
    (
        "PendingAgeTicker.qml",
        include_str!("../../qml/PendingAgeTicker.qml"),
    ),
    ("ShownTicker.qml", include_str!("../../qml/ShownTicker.qml")),
    (
        "ProgramLabel.qml",
        include_str!("../../qml/ProgramLabel.qml"),
    ),
    (
        "GroupVerdictCounts.qml",
        include_str!("../../qml/GroupVerdictCounts.qml"),
    ),
    (
        "GroupPendingBadge.qml",
        include_str!("../../qml/GroupPendingBadge.qml"),
    ),
    (
        "BackgroundGroupBar.qml",
        include_str!("../../qml/BackgroundGroupBar.qml"),
    ),
    ("StackNav.qml", include_str!("../../qml/StackNav.qml")),
    (
        "InspectorPanel.qml",
        include_str!("../../qml/InspectorPanel.qml"),
    ),
    (
        "ConnectionDetailPage.qml",
        include_str!("../../qml/ConnectionDetailPage.qml"),
    ),
    (
        "ConnectionList.qml",
        include_str!("../../qml/ConnectionList.qml"),
    ),
    (
        "DecideLaterButton.qml",
        include_str!("../../qml/DecideLaterButton.qml"),
    ),
    ("RuleButton.qml", include_str!("../../qml/RuleButton.qml")),
    ("MapBand.qml", include_str!("../../qml/MapBand.qml")),
    (
        "MapBandState.qml",
        include_str!("../../qml/MapBandState.qml"),
    ),
    ("MapMarker.qml", include_str!("../../qml/MapMarker.qml")),
    ("MapView.qml", include_str!("../../qml/MapView.qml")),
    (
        "MapDrilldown.qml",
        include_str!("../../qml/MapDrilldown.qml"),
    ),
    ("MapFocus.qml", include_str!("../../qml/MapFocus.qml")),
    (
        "MapHierarchy.qml",
        include_str!("../../qml/MapHierarchy.qml"),
    ),
    (
        "MapDestinationsPopup.qml",
        include_str!("../../qml/MapDestinationsPopup.qml"),
    ),
    ("MapCamera.qml", include_str!("../../qml/MapCamera.qml")),
    (
        "MapNavigation.qml",
        include_str!("../../qml/MapNavigation.qml"),
    ),
    ("MonitorPane.qml", include_str!("../../qml/MonitorPane.qml")),
    (
        "LevelRuleActions.qml",
        include_str!("../../qml/LevelRuleActions.qml"),
    ),
    (
        "DaemonHealthPage.qml",
        include_str!("../../qml/DaemonHealthPage.qml"),
    ),
    (
        "HostFirewallEdit.qml",
        include_str!("../../qml/HostFirewallEdit.qml"),
    ),
    (
        "HostFirewallPage.qml",
        include_str!("../../qml/HostFirewallPage.qml"),
    ),
    (
        "HostFirewallZone.qml",
        include_str!("../../qml/HostFirewallZone.qml"),
    ),
    (
        "DenyStatusSection.qml",
        include_str!("../../qml/DenyStatusSection.qml"),
    ),
    (
        "DiagnosticsPage.qml",
        include_str!("../../qml/DiagnosticsPage.qml"),
    ),
    (
        "CuratedGroupsPage.qml",
        include_str!("../../qml/CuratedGroupsPage.qml"),
    ),
    (
        "CuratedGroupsStep.qml",
        include_str!("../../qml/CuratedGroupsStep.qml"),
    ),
    (
        "DnsConsentDialog.qml",
        include_str!("../../qml/DnsConsentDialog.qml"),
    ),
    ("GeoPage.qml", include_str!("../../qml/GeoPage.qml")),
    (
        "RoundedSurface.qml",
        include_str!("../../qml/RoundedSurface.qml"),
    ),
    (
        "RoundedButton.qml",
        include_str!("../../qml/RoundedButton.qml"),
    ),
    (
        "RoundedFieldFrame.qml",
        include_str!("../../qml/RoundedFieldFrame.qml"),
    ),
    (
        "RoundedField.qml",
        include_str!("../../qml/RoundedField.qml"),
    ),
    (
        "RoundedTextArea.qml",
        include_str!("../../qml/RoundedTextArea.qml"),
    ),
    (
        "GuardedButton.qml",
        include_str!("../../qml/GuardedButton.qml"),
    ),
    (
        "VerdictButton.qml",
        include_str!("../../qml/VerdictButton.qml"),
    ),
    (
        "GuardedToolButton.qml",
        include_str!("../../qml/GuardedToolButton.qml"),
    ),
    (
        "GuardedSwitch.qml",
        include_str!("../../qml/GuardedSwitch.qml"),
    ),
    (
        "NavigableRow.qml",
        include_str!("../../qml/NavigableRow.qml"),
    ),
    (
        "FocusOrderListView.qml",
        include_str!("../../qml/FocusOrderListView.qml"),
    ),
    (
        "GuardedRadioButton.qml",
        include_str!("../../qml/GuardedRadioButton.qml"),
    ),
    (
        "RoundedCheckBox.qml",
        include_str!("../../qml/RoundedCheckBox.qml"),
    ),
    (
        "RoundedComboBox.qml",
        include_str!("../../qml/RoundedComboBox.qml"),
    ),
    (
        "GeoDatabaseSettings.qml",
        include_str!("../../qml/GeoDatabaseSettings.qml"),
    ),
    (
        "InlineVerdicts.qml",
        include_str!("../../qml/InlineVerdicts.qml"),
    ),
    ("main.qml", MAIN_QML),
    ("MakeRuleOutcomes.qml", MAKE_RULE_OUTCOMES),
    (
        "MakeRuleSheet.qml",
        include_str!("../../qml/MakeRuleSheet.qml"),
    ),
    (
        "OnboardingPage.qml",
        include_str!("../../qml/OnboardingPage.qml"),
    ),
    ("PendingDecisionSheet.qml", PENDING_SHEET),
    (
        "ProfileAuditSection.qml",
        include_str!("../../qml/ProfileAuditSection.qml"),
    ),
    ("ProfilesPage.qml", PROFILES_PAGE),
    ("ScheduleSheet.qml", include_str!("../../qml/ScheduleSheet.qml")),
    ("WeeklySchedule.qml", include_str!("../../qml/WeeklySchedule.qml")),
    (
        "PromptReviewSheet.qml",
        include_str!("../../qml/PromptReviewSheet.qml"),
    ),
    (
        "PromptSlotBanner.qml",
        include_str!("../../qml/PromptSlotBanner.qml"),
    ),
    ("RecommendedRulesPage.qml", RECOMMENDED_PAGE),
    ("RuleEditorSheet.qml", EDITOR_SHEET),
    ("RuleSimulatorSheet.qml", SIMULATOR_SHEET),
    ("RulesImportSheet.qml", IMPORT_SHEET),
    (
        "RulesEmptyPlaceholder.qml",
        include_str!("../../qml/RulesEmptyPlaceholder.qml"),
    ),
    (
        "RuleOverlapNote.qml",
        include_str!("../../qml/RuleOverlapNote.qml"),
    ),
    (
        "RulesInsightsText.qml",
        include_str!("../../qml/RulesInsightsText.qml"),
    ),
    ("RuleHealthSheet.qml", include_str!("../../qml/RuleHealthSheet.qml")),
    ("RulesPage.qml", RULES_PAGE),
    (
        "RulesInspectorSheet.qml",
        include_str!("../../qml/RulesInspectorSheet.qml"),
    ),
    ("ScannerPage.qml", include_str!("../../qml/ScannerPage.qml")),
    ("SizedOverlaySheet.qml", SIZED_SHEET),
    ("StatusPage.qml", include_str!("../../qml/StatusPage.qml")),
    ("StatusRow.qml", include_str!("../../qml/StatusRow.qml")),
    ("TrafficPage.qml", include_str!("../../qml/TrafficPage.qml")),
    ("Theme.qml", include_str!("../../qml/Theme.qml")),
    ("TextTrace.qml", include_str!("../../qml/TextTrace.qml")),
    ("TrayMenu.qml", include_str!("../../qml/TrayMenu.qml")),
];
