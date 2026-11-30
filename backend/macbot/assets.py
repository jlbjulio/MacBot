import gc
import threading

MODELS = {
    "embedding": ("google/embeddinggemma-2", "914f7f89142e33e77833254d9c9b90c3cef7303b"),
    "image": ("unsloth/ERNIE-Image-Turbo-GGUF", "a38270280633a5d318a9f51c18ef95eefb07c423"),
    "ocr": ("PaddlePaddle/PaddleOCR-VL-1.6-GGUF", "511b09642bb324401f15f97cc23bc67e8f0a291d"),
    "voice": ("fastrtc/kokoro-onnx", "8d07950c9b6c87ce6809e9bba7bd494336217c2a"),
    "verifier": ("MoritzLaurer/mDeBERTa-v3-base-xnli-multilingual-nli-2mil7", "b5113eb38ab63efdd7f280f8c144ea8b13f978ce"),
    "whisper": ("Systran/faster-whisper-small", "536b0662742c02347bc0e980a01041f333bce120"),
    "reranker": ("cross-encoder/mmarco-mMiniLMv2-L12-H384-v1", "1427fd652930e4ba29e8149678df786c240d8825"),
}
VOICE_FILES = ("kokoro-v1.0.onnx", "voices-v1.0.bin")


def prepare_asset(directory, name):
    from .setup import download_asset
    return download_asset(directory, name)


class GemmaEmbeddings:
    dimension = 768
    collection = "embeddinggemma2_914f7f89_768_v1"

    def __init__(self, directory):
        self.directory = directory
        self.model = None
        self.encoders = None
        self.lock = threading.RLock()

    def load(self, media=False, modality="text"):
        with self.lock:
            if self.model is not None and self.encoders == modality:
                return
            self.release()
            import torch
            from sentence_transformers import SentenceTransformer

            torch.set_num_threads(4)
            path = prepare_asset(self.directory, "embedding")
            options = {"vision_config": None, "audio_config": None} if not media else (
                {"vision_config": None} if modality == "audio" else {"audio_config": None})
            self.model = SentenceTransformer(str(path), device="cpu", config_kwargs=options,
                                            model_kwargs={"dtype": torch.float32}, local_files_only=True)
            self.encoders = modality

    def encode(self, values, query=False, media=False):
        with self.lock:
            modality = "audio" if media and any(isinstance(v, dict) and "audio" in v for v in values) else "vision" if media else "text"
            self.load(media=media, modality=modality)
            assert self.model is not None
            options = {"normalize_embeddings": True, "batch_size": 1, "show_progress_bar": False}
            if not media:
                options["prompt_name"] = "SearchQuery" if query else "Document"
            elif any(isinstance(value, dict) and "video" in value for value in values):
                options["processing_kwargs"] = {"video": {"do_sample_frames": False}}
            return self.model.encode(values, **options)

    def release(self):
        with self.lock:
            self.model = None
            self.encoders = None
            gc.collect()
