from macbot.retrieval import RetrievalIndex


def test_qdrant_filters_out_other_conversations(tmp_path):
    from qdrant_client import QdrantClient, models

    class Embedding:
        def encode(self, texts, query=False):
            import numpy as np

            return [np.array([1.0, 0.0]) for _ in texts]

    index = RetrievalIndex(tmp_path)
    index.client = QdrantClient(":memory:")
    index.gemma = Embedding()
    index.client.create_collection(
        index.collection, vectors_config=models.VectorParams(size=2, distance=models.Distance.COSINE)
    )
    index.client.upsert(
        index.collection,
        points=[
            models.PointStruct(id=1, vector=[1.0, 0.0], payload={"upload_id": "allowed", "text": "visible"}),
            models.PointStruct(
                id=2, vector=[1.0, 0.0], payload={"upload_id": "other-chat", "text": "private"}
            ),
        ],
    )
    result = index.search("question", ["allowed"])
    assert [item["text"] for item in result] == ["visible"]
    index.close()


def test_reranker_reorders_wide_vector_results(tmp_path):
    from qdrant_client import QdrantClient, models

    class Embedding:
        def encode(self, texts, query=False):
            import numpy as np
            return [np.array([1.0, 0.0]) for _ in texts]

    class Reranker:
        def predict(self, pairs, **options):
            return [float(text.startswith("best")) for _, text in pairs]

    index = RetrievalIndex(tmp_path)
    index.client = QdrantClient(":memory:")
    index.gemma, index.reranker = Embedding(), Reranker()
    index.client.create_collection(index.collection, vectors_config=models.VectorParams(size=2, distance=models.Distance.COSINE))
    index.client.upsert(index.collection, points=[
        models.PointStruct(id=i, vector=[1.0, 0.1 * i], payload={"upload_id": "doc", "text": "best" if i == 7 else f"other {i}"})
        for i in range(8)])
    result = index.search("question", ["doc"], limit=2)
    assert len(result) == 2 and result[0]["text"] == "best"
    index.close()


def test_chunking_preserves_token_boundaries_and_full_tail(tmp_path):
    from tokenizers import Tokenizer
    from tokenizers.models import WordLevel
    from tokenizers.pre_tokenizers import Whitespace

    index = RetrievalIndex(tmp_path)
    tokenizer = Tokenizer(WordLevel({"[UNK]": 0, "dato": 1, "final": 2}, unk_token="[UNK]"))
    tokenizer.pre_tokenizer = Whitespace()
    index.tokenizer = tokenizer
    text = " ".join(["dato"] * 700 + ["final"])
    chunks = list(index.chunks(text))
    assert all(len(tokenizer.encode(chunk["text"], add_special_tokens=False).ids) <= 320 for chunk in chunks)
    assert chunks[-1]["text"].endswith("final")
