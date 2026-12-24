// Reviewed entry points of @rightkit/agent-ui-web: the names each one exports. Keys are the reviewed export surface.
export const entries = {
  ".": {"values":["DAEMON_CALL_TIMEOUT_MS","DaemonProvider","EMPTY_USAGE","SessionProvider","UnconfirmedMessageError","buildSessionMessageBody","daemonFetch","daemonHeaders","eventStreamUrl","hasOutgoingPayload","hostAppName","looksLikeDiff","messageFromProtocolEvent","protocolEventKinds","safeLinkHref","setHostAppName","totalTokens","useDaemon","useSession"],"types":["Attachment","BaseProtocolEvent","CreateSessionRequest","DaemonConfig","DaemonContextValue","DaemonDefaults","DisplayEventMessage","DisplayRole","Msg","ProtocolEvent","Role","SessionContextValue","SessionEffort","ToolCall","TranscriptLikeMessage","UsageState","UsageUpdated"]},
  "./appName": {"values":["hostAppName","setHostAppName"]},
  "./offlineShell.js": {"file":[".","/","d","i","s","t","/","o","f","f","l","i","n","e","S","h","e","l","l",".","j","s"]},
  "./package.json": {"file":[".","/","p","a","c","k","a","g","e",".","j","s","o","n"]},
  "./markdownSecurity": {"values":["escapeHtml","safeLinkHref"]},
  "./contexts/SessionContext": {"values":["SessionProvider","UnconfirmedMessageError","useSession"],"types":["Attachment","CreateSessionRequest","Msg","Role","SessionContextValue","SessionEffort"]},
  "./contexts/DaemonContext": {"values":["DAEMON_CALL_TIMEOUT_MS","DaemonProvider","daemonFetch","daemonHeaders","eventStreamUrl","useDaemon"],"types":["DaemonConfig","DaemonContextValue","DaemonDefaults"]},
  "./components/diffUtils": {"values":["looksLikeDiff"]},
  "./markdownParser": {"values":["parseBlocks","parseInline"],"types":["BlockToken","InlineToken","TableAlignment","TableToken"]},
  "./components/useComposer": {"values":["useComposer"],"types":["ComposerOptions"]},
  "./components/useTranscriptWindow": {"values":["BUFFER_PX","ESTIMATED_HEIGHT","computeWindow","matchingMessageIds","stepMatch","useTranscriptSearch","useTranscriptWindow"],"types":["TranscriptRow","UseTranscriptWindowOptions","VirtualState"]},
  "./components/inputBarHelpers": {"values":["ACCEPTED_TYPES","fileToAttachment","filesToAttachments","imageFilesFromClipboard","matchCommands"],"types":["CommandInfo"]},
  "./components/diffParse": {"values":["COLLAPSE_THRESHOLD","INITIAL_SHOW","gutterNumber","parseDiff","visibleDiffLines"],"types":["DiffLine"]},
  "./contexts/usage": {"values":["EMPTY_USAGE","totalTokens"],"types":["UsageState"]},
};
