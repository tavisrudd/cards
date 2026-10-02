# Local tokenizer vocabulary

`cl100k_base.tiktoken` is the OpenAI tiktoken vocabulary from
https://openaipublic.blob.core.windows.net/encodings/cl100k_base.tiktoken.
SHA-256: `223921b76ee99bde995b7ff738513eef100fb51d18c93597a113bcffe865b2a7`.
The upstream MIT license is in `LICENSE.tiktoken`.

`card_tokens.py` reads this file directly. Runtime counting never calls
`tiktoken.get_encoding`, fetches remote data, or requires a writable cache.
This is an exact cl100k_base plain-text count and an estimate for other
model tokenizers; it excludes conversation and tool-message overhead.
