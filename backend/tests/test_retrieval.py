import pytest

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


def wide_index(tmp_path, payloads):
    from qdrant_client import QdrantClient, models

    class Embedding:
        def encode(self, texts, query=False):
            import numpy as np
            return [np.array([1.0, 0.0]) for _ in texts]

    index = RetrievalIndex(tmp_path)
    index.client = QdrantClient(":memory:")
    index.gemma = Embedding()
    index.client.create_collection(index.collection, vectors_config=models.VectorParams(size=2, distance=models.Distance.COSINE))
    index.client.upsert(index.collection, points=[
        models.PointStruct(id=i, vector=[1.0, 0.1 * i], payload={"upload_id": "doc", **payload})
        for i, payload in enumerate(payloads)])
    return index


def test_rerank_keeps_media_in_its_vector_slot(tmp_path):
    class Reranker:
        def predict(self, pairs, **options):
            return [float(text == "best") for _, text in pairs]

    index = wide_index(tmp_path, [{"text": "best"}, {"text": "shot one", "kind": "image"},
                                  {"text": "shot two", "kind": "image"}, *({"text": f"other {i}"} for i in range(5))])
    index.reranker = Reranker()
    assert [item["text"] for item in index.search("question", ["doc"], limit=3)] == ["best", "shot one", "shot two"]
    index.close()


def test_missing_reranker_keeps_vector_order_without_downloading(tmp_path, monkeypatch):
    from macbot import assets, setup
    monkeypatch.setattr(setup, "asset_ready", lambda directory, name: False)
    monkeypatch.setattr(assets, "prepare_asset", lambda *args: pytest.fail("Search must not download the reranker"))
    index = wide_index(tmp_path, [{"text": f"passage {i}"} for i in range(6)])
    assert [item["text"] for item in index.search("question", ["doc"], limit=2)] == ["passage 0", "passage 1"]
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
