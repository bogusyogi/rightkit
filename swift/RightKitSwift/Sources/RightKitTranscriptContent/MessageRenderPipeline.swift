/// A chat message made ready to draw: its links are normalized, the host's parser turns the
/// result into what the host's view draws, and that is kept by the message text. The package
/// takes no Markdown library, so `Content` and the parser are the host's.
public struct MessageRenderPipeline<Content>: Sendable {
    private let linkNormalizer: MessageLinkNormalizer
    private let parse: @Sendable (String) -> Content
    private let cache: RenderCache<Content>

    /// - Parameters:
    ///   - maxEntries: how many messages are kept, oldest dropped first.
    ///   - parse: called with the normalized text.
    public init(
        linkNormalizer: MessageLinkNormalizer = .live,
        maxEntries: Int = 300,
        parse: @escaping @Sendable (String) -> Content
    ) {
        self.linkNormalizer = linkNormalizer
        self.parse = parse
        self.cache = RenderCache(maxEntries: maxEntries)
    }

    public func render(_ raw: String) -> Content {
        cache.value(for: raw) { parse(linkNormalizer.normalize(raw)) }
    }
}
