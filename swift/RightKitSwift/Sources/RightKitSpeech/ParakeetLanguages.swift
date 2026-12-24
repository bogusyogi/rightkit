#if !os(watchOS) // RightKitSpeech is iOS/macOS; the watch recorder is RightKitAudio
/// The languages a Parakeet model recognises, as English names.
public enum ParakeetLanguages {
    public static let tdtV3 = [
        "English", "Spanish", "French", "German", "Italian", "Portuguese", "Dutch", "Russian",
        "Ukrainian", "Polish", "Czech", "Slovak", "Slovenian", "Croatian", "Bulgarian",
        "Romanian", "Hungarian", "Greek", "Finnish", "Swedish", "Danish", "Estonian",
        "Latvian", "Lithuanian", "Maltese",
    ]
}
#endif
