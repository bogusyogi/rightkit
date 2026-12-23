// Reviewed entry points of @rightkit/agent-ui-web: the names each one exports. Keys are the reviewed export surface.
export const entries = {
  ".": {"values":["DAEMON_CALL_TIMEOUT_MS","DaemonProvider","DiffView","EMPTY_USAGE","InputBar","Markdown","ModelSelector","SessionProvider","TranscriptPanel","UsagePanel","buildSessionMessageBody","daemonFetch","daemonHeaders","eventStreamUrl","hasOutgoingPayload","hostAppName","looksLikeDiff","messageFromProtocolEvent","protocolEventKinds","safeLinkHref","setHostAppName","useDaemon","useSession"],"types":["Attachment","BaseProtocolEvent","CreateSessionRequest","DaemonConfig","DaemonContextValue","DaemonDefaults","DisplayEventMessage","DisplayRole","Msg","ProtocolEvent","Role","SessionContextValue","SessionEffort","ToolCall","TranscriptLikeMessage","UsageState","UsageUpdated"]},
  "./App": {"values":["default"]},
  "./App.css": {"file":"./dist/App.css"},
  "./Markdown.css": {"file":"./dist/Markdown.css"},
  "./appName": {"values":["hostAppName","setHostAppName"]},
  "./package.json": {"file":"./package.json"},
  "./styles.css": {"file":"./dist/styles.css"},
  "./markdownSecurity": {"values":["safeLinkHref"]},
  "./contexts/SessionContext": {"values":["SessionProvider","useSession"],"types":["Attachment","CreateSessionRequest","Msg","Role","SessionContextValue","SessionEffort"]},
  "./contexts/DaemonContext": {"values":["DAEMON_CALL_TIMEOUT_MS","DaemonProvider","daemonFetch","daemonHeaders","eventStreamUrl","useDaemon"],"types":["DaemonConfig","DaemonContextValue","DaemonDefaults"]},
  "./components/diffUtils": {"values":["looksLikeDiff"]},
  "./components/UsagePanel": {"values":["EMPTY_USAGE","UsagePanel"],"types":["UsageState"]},
  "./markdownParser": {"values":["parseBlocks","parseInline"],"types":["BlockToken","InlineToken","TableAlignment","TableToken"]},
  "./components/useTranscriptWindow": {"values":["BUFFER_PX","ESTIMATED_HEIGHT","computeWindow","useTranscriptWindow"],"types":["TranscriptRow","UseTranscriptWindowOptions","VirtualState"]},
  "./components/inputBarHelpers": {"values":["ACCEPTED_TYPES","commandActionKind","fileToAttachment"],"types":["CommandInfo","CommandResult"]},
  "./components/diffParse": {"values":["COLLAPSE_THRESHOLD","INITIAL_SHOW","parseDiff"],"types":["DiffLine"]},
};
