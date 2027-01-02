"""Python bindings for rust-tts-wrapper via ctypes.

Two layers are provided:

* :class:`TTSClient` — a thin wrapper around the C ABI. Returns plain Python
  types. Use this when you want full control and no extra dependencies.
* :class:`RustTtsClient` — a subclass of ``tts_wrapper.tts.TTSClient`` (the
  pure-Python ``tts-wrapper`` package on PyPI) so projects that already use
  that surface can swap backends with one import change.

The native library is loaded from the same directory as this file. Set
``RUST_TTS_WRAPPER_LIB`` to point at a different path if needed.
"""

from __future__ import annotations

import ctypes
import json
import os
import platform
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Dict, List, Optional, Tuple

# ---------------------------------------------------------------------------
# ctypes setup
# ---------------------------------------------------------------------------

_lib = None

AUDIO_CB = ctypes.CFUNCTYPE(
    None, ctypes.POINTER(ctypes.c_uint8), ctypes.c_size_t, ctypes.c_void_p
)
BOUNDARY_CB = ctypes.CFUNCTYPE(
    None,
    ctypes.c_char_p,   # word
    ctypes.c_int32,    # char_offset (-1 when unknown)
    ctypes.c_int32,    # char_len    (-1 when unknown)
    ctypes.c_float,    # start_s
    ctypes.c_float,    # end_s
    ctypes.c_int32,    # estimated (1 = proportional estimate, 0 = measured)
    ctypes.c_void_p,   # userdata
)
MARK_CB = ctypes.CFUNCTYPE(
    None,
    ctypes.c_char_p,   # name
    ctypes.c_int32,    # char_offset (-1 when unknown)
    ctypes.c_float,    # start_s
    ctypes.c_float,    # end_s
    ctypes.c_void_p,   # userdata
)
VISEME_CB = ctypes.CFUNCTYPE(
    None,
    ctypes.c_int32,    # viseme_id
    ctypes.c_float,    # offset_s
    ctypes.c_void_p,   # userdata
)
VOID_CB = ctypes.CFUNCTYPE(None, ctypes.c_void_p)
# #102 model install: (fraction, stage, userdata) / cancelled(userdata)
INSTALL_PROGRESS_CB = ctypes.CFUNCTYPE(
    None, ctypes.c_double, ctypes.c_char_p, ctypes.c_void_p
)
INSTALL_CANCEL_CB = ctypes.CFUNCTYPE(ctypes.c_bool, ctypes.c_void_p)
ERROR_CB = ctypes.CFUNCTYPE(None, ctypes.c_char_p, ctypes.c_void_p)


class _TtsVoiceC(ctypes.Structure):
    """Mirror of `tts_voice` in include/tts_wrapper.h."""

    _fields_ = [
        ("id", ctypes.c_char_p),
        ("name", ctypes.c_char_p),
        ("language", ctypes.c_char_p),
        ("gender", ctypes.c_char_p),
        ("engine", ctypes.c_char_p),
    ]


class _TtsEngineInfoC(ctypes.Structure):
    """Mirror of `tts_engine_info` in include/tts_wrapper.h."""

    _fields_ = [
        ("id", ctypes.c_char_p),
        ("name", ctypes.c_char_p),
        ("needs_credentials", ctypes.c_bool),
        ("credential_keys_json", ctypes.c_char_p),
    ]


def _default_lib_path() -> Path:
    here = Path(__file__).parent
    system = platform.system()
    if system == "Linux":
        return here / "librust_tts_wrapper.so"
    if system == "Darwin":
        return here / "librust_tts_wrapper.dylib"
    return here / "rust_tts_wrapper.dll"


def _load_lib():
    """Load and configure the native library (cached on first call)."""
    global _lib
    if _lib is not None:
        return _lib

    lib_path = Path(os.environ.get("RUST_TTS_WRAPPER_LIB", _default_lib_path()))
    _lib = ctypes.CDLL(str(lib_path))

    _lib.tts_create.restype = ctypes.c_void_p
    _lib.tts_create.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
    _lib.tts_destroy.restype = None
    _lib.tts_destroy.argtypes = [ctypes.c_void_p]
    _lib.tts_speak.restype = ctypes.c_int32
    _lib.tts_speak.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    _lib.tts_speak_sync.restype = ctypes.c_int32
    _lib.tts_speak_sync.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    _lib.tts_stop.restype = None
    _lib.tts_stop.argtypes = [ctypes.c_void_p]
    _lib.tts_pause.restype = None
    _lib.tts_pause.argtypes = [ctypes.c_void_p]
    _lib.tts_resume.restype = None
    _lib.tts_resume.argtypes = [ctypes.c_void_p]
    _lib.tts_synth_to_bytes.restype = ctypes.c_int32
    _lib.tts_synth_to_bytes.argtypes = [
        ctypes.c_void_p,
        ctypes.c_char_p,
        ctypes.POINTER(ctypes.POINTER(ctypes.c_uint8)),
        ctypes.POINTER(ctypes.c_size_t),
    ]
    _lib.tts_free_bytes.restype = None
    _lib.tts_free_bytes.argtypes = [ctypes.POINTER(ctypes.c_uint8), ctypes.c_size_t]
    _lib.tts_set_voice.restype = None
    _lib.tts_set_voice.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    _lib.tts_set_rate.restype = None
    _lib.tts_set_rate.argtypes = [ctypes.c_void_p, ctypes.c_float]
    _lib.tts_set_pitch.restype = None
    _lib.tts_set_pitch.argtypes = [ctypes.c_void_p, ctypes.c_float]
    _lib.tts_engine_streams.restype = ctypes.c_int32
    _lib.tts_engine_streams.argtypes = [ctypes.c_void_p, ctypes.c_float, ctypes.c_float]
    _lib.tts_get_sample_rate.restype = ctypes.c_int32
    _lib.tts_get_sample_rate.argtypes = [ctypes.c_void_p]
    _lib.tts_set_volume.restype = None
    _lib.tts_set_volume.argtypes = [ctypes.c_void_p, ctypes.c_float]
    _lib.tts_set_on_audio.restype = None
    _lib.tts_set_on_audio.argtypes = [ctypes.c_void_p, AUDIO_CB, ctypes.c_void_p]
    _lib.tts_set_on_boundary.restype = None
    _lib.tts_set_on_boundary.argtypes = [ctypes.c_void_p, BOUNDARY_CB, ctypes.c_void_p]
    _lib.tts_set_on_start.restype = None
    _lib.tts_set_on_start.argtypes = [ctypes.c_void_p, VOID_CB, ctypes.c_void_p]
    _lib.tts_set_on_end.restype = None
    _lib.tts_set_on_end.argtypes = [ctypes.c_void_p, VOID_CB, ctypes.c_void_p]
    _lib.tts_set_on_error.restype = None
    _lib.tts_set_on_error.argtypes = [ctypes.c_void_p, ERROR_CB, ctypes.c_void_p]
    _lib.tts_get_voices.restype = ctypes.c_int32
    _lib.tts_get_voices.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(ctypes.POINTER(_TtsVoiceC)),
        ctypes.POINTER(ctypes.c_int32),
    ]
    _lib.tts_free_voices.restype = None
    _lib.tts_free_voices.argtypes = [ctypes.POINTER(_TtsVoiceC), ctypes.c_int32]
    # #179: the full language array per voice (ABI-additive).
    if hasattr(_lib, "tts_get_voices_json"):
        _lib.tts_get_voices_json.restype = ctypes.c_void_p  # owned char*
        _lib.tts_get_voices_json.argtypes = [ctypes.c_void_p]
    _lib.tts_get_engine_count.restype = ctypes.c_int32
    _lib.tts_get_engines.restype = ctypes.c_int32
    _lib.tts_get_engines.argtypes = [
        ctypes.POINTER(ctypes.POINTER(_TtsEngineInfoC)),
        ctypes.POINTER(ctypes.c_int32),
    ]
    _lib.tts_free_engines.restype = None
    _lib.tts_free_engines.argtypes = [ctypes.POINTER(_TtsEngineInfoC), ctypes.c_int32]
    _lib.tts_set_on_mark.restype = None
    _lib.tts_set_on_mark.argtypes = [ctypes.c_void_p, MARK_CB, ctypes.c_void_p]
    _lib.tts_set_on_viseme.restype = None
    _lib.tts_set_on_viseme.argtypes = [ctypes.c_void_p, VISEME_CB, ctypes.c_void_p]
    _lib.tts_speak_ssml.restype = ctypes.c_int32
    _lib.tts_speak_ssml.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
    # GH #68/#69 additions (ABI-additive).
    _lib.tts_get_last_error_code.restype = ctypes.c_uint32
    _lib.tts_get_last_error_code.argtypes = [ctypes.c_void_p]
    _lib.tts_get_last_error_detail_json.restype = ctypes.c_void_p  # owned char*
    _lib.tts_get_last_error_detail_json.argtypes = [ctypes.c_void_p]
    _lib.tts_free_string.restype = None
    _lib.tts_free_string.argtypes = [ctypes.c_void_p]
    _lib.tts_get_engine_setups_json.restype = ctypes.c_void_p  # owned char*
    _lib.tts_get_engine_setups_json.argtypes = []
    _lib.tts_check_credentials.restype = ctypes.c_int32
    _lib.tts_check_credentials.argtypes = [ctypes.c_void_p]
    # #102 model-management additions (ABI-additive).
    _lib.tts_models_json.restype = ctypes.c_void_p  # owned char*
    _lib.tts_models_json.argtypes = [ctypes.c_char_p]
    _lib.tts_model_info_json.restype = ctypes.c_void_p
    _lib.tts_model_info_json.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
    _lib.tts_model_install.restype = ctypes.c_bool
    _lib.tts_model_install.argtypes = [
        ctypes.c_char_p,
        ctypes.c_char_p,
        INSTALL_PROGRESS_CB,
        INSTALL_CANCEL_CB,
        ctypes.c_void_p,
    ]
    _lib.tts_model_uninstall.restype = ctypes.c_bool
    _lib.tts_model_uninstall.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
    _lib.tts_models_dir.restype = ctypes.c_void_p
    _lib.tts_models_dir.argtypes = [ctypes.c_char_p]
    _lib.tts_search_models_json.restype = ctypes.c_void_p
    _lib.tts_search_models_json.argtypes = [ctypes.c_char_p, ctypes.c_int32]
    _lib.tts_installed_voice_catalog_json.restype = ctypes.c_void_p
    _lib.tts_installed_voice_catalog_json.argtypes = []
    _lib.tts_model_adopt.restype = ctypes.c_bool
    _lib.tts_model_adopt.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
    _lib.tts_create_for_model.restype = ctypes.c_void_p
    _lib.tts_create_for_model.argtypes = [ctypes.c_char_p, ctypes.c_char_p]

    # The GH #68/#69 symbols are additive: an older native build (pre
    # PR #72) does not export them. Probe and give callers a clear
    # error instead of a cryptic AttributeError later (GH #73 review).
    global _models_abi_available
    _models_abi_available = all(
        hasattr(_lib, sym)
        for sym in (
            "tts_models_json",
            "tts_model_info_json",
            "tts_model_install",
            "tts_model_uninstall",
            "tts_models_dir",
            "tts_search_models_json",
            "tts_installed_voice_catalog_json",
            "tts_model_adopt",
            "tts_create_for_model",
        )
    )
    # Voice-cloning additions (tts_clone_*; JSON in/out, owned char*).
    # Probe before configuring signatures so an older native library does
    # not raise AttributeError inside _load_lib().
    global _clone_abi_available
    _clone_abi_available = all(
        hasattr(_lib, sym)
        for sym in (
            "tts_cloning_engines",
            "tts_clone_consent_spec",
            "tts_clone_voice",
            "tts_poll_clone",
            "tts_delete_clone",
        )
    )
    if _clone_abi_available:
        _lib.tts_cloning_engines.restype = ctypes.c_void_p
        _lib.tts_cloning_engines.argtypes = []
        _lib.tts_clone_consent_spec.restype = ctypes.c_void_p
        _lib.tts_clone_consent_spec.argtypes = [ctypes.c_char_p, ctypes.c_char_p]
        _lib.tts_clone_voice.restype = ctypes.c_void_p
        _lib.tts_clone_voice.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p]
        _lib.tts_poll_clone.restype = ctypes.c_void_p
        _lib.tts_poll_clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p]
        _lib.tts_delete_clone.restype = ctypes.c_void_p
        _lib.tts_delete_clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_char_p]
    global _parity_available
    _parity_available = all(
        hasattr(_lib, sym)
        for sym in (
            "tts_get_last_error_code",
            "tts_get_last_error_detail_json",
            "tts_free_string",
            "tts_get_engine_setups_json",
            "tts_check_credentials",
        )
    )
    return _lib


_parity_available: Optional[bool] = None

_models_abi_available: Optional[bool] = None

_clone_abi_available: Optional[bool] = None

_CLONE_ABI_PRECEDES = (
    "native rust_tts_wrapper predates the voice-cloning ABI "
    "(tts_clone_*); rebuild the library with the `cloning` feature"
)

_MODELS_ABI_PRECEDES = (
    "native rust_tts_wrapper predates the #102 model-management ABI "
    "(PR #103); rebuild the library"
)

_PARITY_PRECEDES = (
    "native rust_tts_wrapper predates the GH #68/#69 ABI (PR #72); "
    "rebuild the library"
)


def _require_parity() -> None:
    if _load_lib() and not _parity_available:
        raise TTSError(_PARITY_PRECEDES)


def _require_clone_abi() -> None:
    if _load_lib() and not _clone_abi_available:
        raise TTSError(_CLONE_ABI_PRECEDES)


def _require_models_abi() -> None:
    if _load_lib() and not _models_abi_available:
        raise TTSError(_MODELS_ABI_PRECEDES)


# ---------------------------------------------------------------------------
# Data classes
# ---------------------------------------------------------------------------


@dataclass
class Voice:
    """A TTS voice with metadata."""

    id: str
    name: str
    language: str
    gender: str = ""
    engine: str = ""
    # #179: the FULL language array (the scalar `language` carries only
    # the first entry) and the default locale, from tts_get_voices_json.
    default_language: str = ""
    languages: List[Dict[str, str]] = field(default_factory=list)

    def __repr__(self) -> str:
        return f"Voice(id={self.id!r}, name={self.name!r}, engine={self.engine!r})"


@dataclass
class EngineInfo:
    """A compiled-in engine descriptor."""

    id: str
    name: str
    needs_credentials: bool
    credential_keys: List[str] = field(default_factory=list)

    def __repr__(self) -> str:
        return f"EngineInfo(id={self.id!r}, name={self.name!r})"


class TTSError(RuntimeError):
    """Raised when a TTS operation fails.

    Message comes from ``tts_get_last_error`` (secret-redacted when the
    structured detail is available). GH #69 attributes:

    * ``code`` — stable numeric :class:`TtsErrorCode` (0 = Unknown)
    * ``code_name`` — e.g. ``"MissingConfiguration"``
    * ``field_key`` — offending settings row ("" when n/a)
    * ``engine_id`` — engine the failure belongs to ("" when unknown)
    * ``display_message`` — safe, display-ready hint (None when n/a)
    """

    def __init__(self, message: str, detail: Optional["ErrorDetail"] = None):
        super().__init__(message)
        self.code = detail.code if detail else TtsErrorCode.UNKNOWN
        self.code_name = detail.code_name if detail else "Unknown"
        self.field_key = detail.field_key if detail else ""
        self.engine_id = detail.engine_id if detail else ""
        self.display_message = detail.display_message if detail else None


class TtsErrorCode:
    """Stable error codes (GH #69) — append-only u32 from the C ABI."""

    UNKNOWN = 0
    MISSING_CONFIGURATION = 1
    INVALID_CONFIGURATION = 2
    CREDENTIALS_REJECTED = 3
    NETWORK_ERROR = 4
    MODEL_NOT_FOUND = 5
    MISSING_NATIVE_DEPENDENCY = 6
    ENGINE_NOT_AVAILABLE = 7
    LANGUAGE_NOT_SUPPORTED = 8
    ENGINE_FAILURE = 9


class CredentialStatus:
    """Tri-state credential check outcomes (GH #69)."""

    VERIFIED = "verified"
    REJECTED = "rejected"
    UNVERIFIED = "unverified"


@dataclass
class ErrorDetail:
    """Structured error detail (GH #69): message is secret-redacted."""

    code: int
    code_name: str
    message: str
    display_message: str = ""
    engine_id: str = ""
    field_key: str = ""

    @classmethod
    def _from_json(cls, raw: str) -> "ErrorDetail":
        d = json.loads(raw)
        return cls(
            code=int(d.get("code", 0)),
            code_name=str(d.get("name", "Unknown")),
            message=str(d.get("message", "")),
            display_message=str(d.get("displayMessage", "")),
            engine_id=str(d.get("engineId", "")),
            field_key=str(d.get("fieldKey", "")),
        )


@dataclass
class CredentialCheckResult:
    """Outcome of :meth:`TTSClient.check_credentials` (GH #69).

    ``status`` is one of :class:`CredentialStatus`; when the check
    itself failed, ``status`` is ``"error"`` and :attr:`error` carries
    the structured detail (e.g. MissingConfiguration with field_key).
    """

    status: str
    error: Optional[ErrorDetail] = None

    @property
    def verified(self) -> bool:
        return self.status == CredentialStatus.VERIFIED


@dataclass
class SetupField:
    """One typed setup/credential field (GH #68)."""

    key: str
    label: str
    kind: str  # secret | filePath | directoryPath | url | choice | number | text
    required: bool = False
    default_value: Optional[str] = None
    choices: List[str] = field(default_factory=list)
    placeholder: Optional[str] = None
    help_text: Optional[str] = None


@dataclass
class EngineCapabilities:
    """Engine capability flags (GH #68)."""

    supports_rate: bool = False
    supports_pitch: bool = False
    supports_volume: bool = False
    supports_word_timing: bool = False
    supports_ssml: bool = False
    supports_streaming: bool = False
    requires_internet: bool = False
    static_voice_catalog: bool = False
    notes: Optional[str] = None


@dataclass
class LocalModel:
    """One catalogue entry (#102): install state + unified availability.

    ``availability`` is one of ready / needs_download / needs_bundle /
    needs_assets / unverified / blocked / wrong_engine; ``missing``
    (needs_assets) and ``reason`` (blocked) carry the data companions.
    """

    engine: str
    id: str
    name: str
    model_type: str
    quality: str
    languages: List[Tuple[str, str]]
    num_speakers: int
    sample_rate: int
    filesize_mb: float
    license: str
    installed: bool
    update_available: bool
    experimental: bool
    availability: str
    missing: Optional[List[str]] = None
    reason: Optional[str] = None


@dataclass
class InstalledVoice:
    """One speakable installed voice from the ctx-free catalogue (#102)."""

    engine: str
    model: str
    voice: str
    name: str
    languages: List[Tuple[str, str]]


def _model_from_json(m: dict) -> LocalModel:
    return LocalModel(
        engine=str(m.get("engine", "")),
        id=str(m.get("id", "")),
        name=str(m.get("name", "")),
        model_type=str(m.get("model_type", "")),
        quality=str(m.get("quality", "")),
        languages=[
            (str(l.get("code", "")), str(l.get("name", "")))
            for l in (m.get("languages") or [])
        ],
        num_speakers=int(m.get("num_speakers", 1)),
        sample_rate=int(m.get("sample_rate", 0)),
        filesize_mb=float(m.get("filesize_mb", 0.0)),
        license=str(m.get("license", "")),
        installed=bool(m.get("installed", False)),
        update_available=bool(m.get("update_available", False)),
        experimental=bool(m.get("experimental", False)),
        availability=str(m.get("availability", "")),
        missing=[str(x) for x in (m.get("missing") or [])] or None,
        reason=str(m.get("reason")) if m.get("reason") else None,
    )


@dataclass
class EngineSetup:
    """Full setup schema for one engine (GH #68)."""

    id: str
    name: str
    needs_credentials: bool = False
    fields: List[SetupField] = field(default_factory=list)
    capabilities: EngineCapabilities = field(default_factory=EngineCapabilities)
    required_any: List[List[str]] = field(default_factory=list)


# ---------------------------------------------------------------------------
# Client
# ---------------------------------------------------------------------------


class TTSClient:
    """Low-level Python client wrapping the Rust C ABI."""

    def __init__(self, engine_id: str = "system", credentials: Optional[dict] = None):
        self._lib = _load_lib()
        creds_json = json.dumps(credentials or {})
        self._ctx = self._lib.tts_create(engine_id.encode(), creds_json.encode())
        if not self._ctx:
            # GH #69: carry the structured detail (stable code, engine
            # id) from the global create-time error when available.
            detail = self.get_global_last_error_detail()
            message = (detail.message if detail and detail.message else None) or (
                f"Failed to create engine '{engine_id}': {self.get_global_last_error()}"
            )
            raise TTSError(message, detail)
        # Keep strong refs to the ctypes callback wrappers so the GC doesn't
        # collect the function pointer while native code still holds it.
        self._audio_cb_ref: Optional[AUDIO_CB] = None
        self._boundary_cb_ref: Optional[BOUNDARY_CB] = None
        self._start_cb_ref: Optional[VOID_CB] = None
        self._end_cb_ref: Optional[VOID_CB] = None
        self._error_cb_ref: Optional[ERROR_CB] = None
        self._mark_cb_ref: Optional[MARK_CB] = None
        self._viseme_cb_ref: Optional[VISEME_CB] = None

    # --- context manager -----------------------------------------------

    def __enter__(self) -> "TTSClient":
        return self

    def __exit__(self, *_exc) -> None:
        self.close()

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass

    def close(self) -> None:
        ctx = getattr(self, "_ctx", None)
        if ctx:
            self._lib.tts_destroy(ctx)
            self._ctx = None

    # --- synthesis -----------------------------------------------------

    def speak(self, text: str) -> None:
        if self._lib.tts_speak(self._ctx, text.encode()) != 0:
            raise self._error("speak failed")

    def speak_ssml(self, ssml: str) -> None:
        """Speak pre-built SSML (GH #73). Prosody wrapping is bypassed —
        callers embed rate/pitch/volume themselves; engines that parse
        no SSML get it translated to their model-matched dialect."""
        if self._lib.tts_speak_ssml(self._ctx, ssml.encode()) != 0:
            raise self._error("speak_ssml failed")

    def speak_sync(self, text: str) -> None:
        if self._lib.tts_speak_sync(self._ctx, text.encode()) != 0:
            raise self._error("speak_sync failed")

    def synth_to_bytes(self, text: str) -> bytes:
        buf = ctypes.POINTER(ctypes.c_uint8)()
        length = ctypes.c_size_t()
        if self._lib.tts_synth_to_bytes(
            self._ctx, text.encode(), ctypes.byref(buf), ctypes.byref(length)
        ) != 0:
            raise self._error("synth_to_bytes failed")
        data = ctypes.string_at(buf, length.value) if buf and length.value > 0 else b""
        if buf:
            self._lib.tts_free_bytes(buf, length.value)
        return data

    # --- playback control ---------------------------------------------

    def stop(self) -> None:
        self._lib.tts_stop(self._ctx)

    def pause(self) -> None:
        self._lib.tts_pause(self._ctx)

    def resume(self) -> None:
        self._lib.tts_resume(self._ctx)

    # --- per-instance settings ----------------------------------------

    def set_voice(self, voice_id: str) -> None:
        self._lib.tts_set_voice(self._ctx, voice_id.encode())

    def set_rate(self, rate: float) -> None:
        self._lib.tts_set_rate(self._ctx, ctypes.c_float(rate))

    def set_pitch(self, pitch: float) -> None:
        self._lib.tts_set_pitch(self._ctx, ctypes.c_float(pitch))

    def set_volume(self, volume: float) -> None:
        self._lib.tts_set_volume(self._ctx, ctypes.c_float(volume))

    def engine_streams(self, rate: float = 1.0, pitch: float = 1.0) -> bool:
        """Whether this engine hands audio over live at this rate/pitch
        (#237): False means it finishes (or buffers) the whole utterance
        first, so a no-audio watchdog should split the text."""
        return bool(
            self._lib.tts_engine_streams(
                self._ctx, ctypes.c_float(rate), ctypes.c_float(pitch)
            )
        )

    def sample_rate(self) -> int:
        """Sample rate (Hz) of the PCM16 mono audio this engine delivers
        (`synth_to_bytes`, the audio callback): for a local model the
        model's own rate (sherpa-onnx: the loaded model's rate once
        loaded, its registry value before that), so an output converter
        can be sized before the first request (#244). 0 when the engine
        cannot say in advance (cloud engines) or no model is selected —
        then take the rate from the WAV `synth_to_wav` returns."""
        return int(self._lib.tts_get_sample_rate(self._ctx))

    # --- callbacks -----------------------------------------------------

    def on_audio(self, callback: Callable[[bytes], None]) -> None:
        """Register a streaming-audio callback. Pass None to clear."""

        if callback is None:
            self._audio_cb_ref = None
            self._lib.tts_set_on_audio(self._ctx, AUDIO_CB(0), None)
            return

        @AUDIO_CB
        def _cb(data, size, _userdata):
            callback(ctypes.string_at(data, size) if data and size else b"")

        self._audio_cb_ref = _cb  # keep alive
        self._lib.tts_set_on_audio(self._ctx, _cb, None)

    def on_boundary(
        self,
        callback: Optional[Callable[[str, int, int, float, float, bool], None]],
    ) -> None:
        """Register a word-boundary callback. Pass None to clear.

        The callback receives ``(word, char_offset, char_len, start_s,
        end_s, estimated)`` — offsets are UTF-8 bytes into the spoken
        text (-1 when unknown; SAPI reports UTF-16 units).
        """

        if callback is None:
            self._boundary_cb_ref = None
            self._lib.tts_set_on_boundary(self._ctx, BOUNDARY_CB(0), None)
            return

        @BOUNDARY_CB
        def _cb(word, char_offset, char_len, start, end, estimated, _userdata):
            callback(
                word.decode() if word else "",
                char_offset,
                char_len,
                start,
                end,
                bool(estimated),
            )

        self._boundary_cb_ref = _cb
        self._lib.tts_set_on_boundary(self._ctx, _cb, None)

    def on_mark(
        self, callback: Optional[Callable[[str, int, float, float], None]]
    ) -> None:
        """Register a mark/bookmark callback (SSML ``<mark>``), GH #73.

        Receives ``(name, char_offset, start_s, end_s)``; char_offset
        is -1 when unknown. Pass None to clear.
        """
        if callback is None:
            self._mark_cb_ref = None
            self._lib.tts_set_on_mark(self._ctx, MARK_CB(0), None)
            return

        @MARK_CB
        def _cb(name, char_offset, start, end, _userdata):
            callback(
                name.decode() if name else "",
                char_offset,
                start,
                end,
            )

        self._mark_cb_ref = _cb
        self._lib.tts_set_on_mark(self._ctx, _cb, None)

    def on_viseme(self, callback: Optional[Callable[[int, float], None]]) -> None:
        """Register a viseme callback for lip-sync (GH #73).

        Receives ``(viseme_id, offset_s)``. Pass None to clear.
        """
        if callback is None:
            self._viseme_cb_ref = None
            self._lib.tts_set_on_viseme(self._ctx, VISEME_CB(0), None)
            return

        @VISEME_CB
        def _cb(viseme_id, offset_s, _userdata):
            callback(viseme_id, offset_s)

        self._viseme_cb_ref = _cb
        self._lib.tts_set_on_viseme(self._ctx, _cb, None)

    def on_start(self, callback: Optional[Callable[[], None]]) -> None:
        """Register a speech-started callback. Pass None to clear."""
        if callback is None:
            self._start_cb_ref = None
            self._lib.tts_set_on_start(self._ctx, VOID_CB(0), None)
            return

        @VOID_CB
        def _cb(_userdata):
            callback()

        self._start_cb_ref = _cb
        self._lib.tts_set_on_start(self._ctx, _cb, None)

    def on_end(self, callback: Optional[Callable[[], None]]) -> None:
        """Register a speech-completed callback. Pass None to clear."""
        if callback is None:
            self._end_cb_ref = None
            self._lib.tts_set_on_end(self._ctx, VOID_CB(0), None)
            return

        @VOID_CB
        def _cb(_userdata):
            callback()

        self._end_cb_ref = _cb
        self._lib.tts_set_on_end(self._ctx, _cb, None)

    def on_error(self, callback: Optional[Callable[[str], None]]) -> None:
        """Register an error callback. Pass None to clear."""
        if callback is None:
            self._error_cb_ref = None
            self._lib.tts_set_on_error(self._ctx, ERROR_CB(0), None)
            return

        @ERROR_CB
        def _cb(error, _userdata):
            callback(error.decode() if error else "unknown error")

        self._error_cb_ref = _cb
        self._lib.tts_set_on_error(self._ctx, _cb, None)

    # --- enumeration ---------------------------------------------------

    def get_voices(self) -> List[Voice]:
        arr = ctypes.POINTER(_TtsVoiceC)()
        count = ctypes.c_int32()
        if self._lib.tts_get_voices(self._ctx, ctypes.byref(arr), ctypes.byref(count)) != 0:
            raise self._error("get_voices failed")

        voices: List[Voice] = []
        for i in range(count.value):
            v = arr[i]
            voices.append(
                Voice(
                    id=v.id.decode() if v.id else "",
                    name=v.name.decode() if v.name else "",
                    language=v.language.decode() if v.language else "",
                    gender=v.gender.decode() if v.gender else "",
                    engine=v.engine.decode() if v.engine else "",
                )
            )
        if arr and count.value > 0:
            self._lib.tts_free_voices(arr, count.value)
        # #179: attach the full language array + default locale when the
        # native library exposes it (same order/identity as the list above).
        json_fn = getattr(self._lib, "tts_get_voices_json", None)
        if json_fn is not None:
            ptr = json_fn(self._ctx)
            if ptr:
                try:
                    raw = ctypes.cast(ptr, ctypes.c_char_p).value or b"[]"
                    detailed = json.loads(raw)
                finally:
                    self._lib.tts_free_string(ptr)
                for voice, extra in zip(voices, detailed):
                    voice.default_language = extra.get("defaultLanguage", "")
                    voice.languages = extra.get("languages", [])
        return voices

    @classmethod
    def list_engines(cls) -> List[EngineInfo]:
        """Return the list of engines compiled into this build."""
        lib = _load_lib()
        arr = ctypes.POINTER(_TtsEngineInfoC)()
        count = ctypes.c_int32()
        if lib.tts_get_engines(ctypes.byref(arr), ctypes.byref(count)) != 0:
            err = lib.tts_get_last_error(None)
            raise TTSError(err.decode() if err else "tts_get_engines failed")

        engines: List[EngineInfo] = []
        for i in range(count.value):
            e = arr[i]
            keys_json = e.credential_keys_json.decode() if e.credential_keys_json else "[]"
            try:
                keys = json.loads(keys_json)
                if not isinstance(keys, list):
                    keys = []
            except json.JSONDecodeError:
                keys = []
            engines.append(
                EngineInfo(
                    id=e.id.decode() if e.id else "",
                    name=e.name.decode() if e.name else "",
                    needs_credentials=bool(e.needs_credentials),
                    credential_keys=keys,
                )
            )
        if arr and count.value > 0:
            lib.tts_free_engines(arr, count.value)
        return engines

    @classmethod
    def engine_count(cls) -> int:
        """Number of engines available. Convenience over list_engines()."""
        return int(_load_lib().tts_get_engine_count())

    # --- error handling ------------------------------------------------

    def get_last_error(self) -> Optional[str]:
        """Last error for this context, or None if none."""
        ptr = self._lib.tts_get_last_error(self._ctx)
        return ptr.decode() if ptr else None

    def get_last_error_code(self) -> int:
        """Stable classification of the last error (0 = none, GH #69).

        Values are :class:`TtsErrorCode` constants. Returns 0 after
        close (the per-context slot is gone — never the global one).
        """
        _require_parity()
        if not self._ctx:
            return 0
        return int(self._lib.tts_get_last_error_code(self._ctx))

    def get_last_error_detail(self) -> Optional[ErrorDetail]:
        """Structured detail of the last error, or None (GH #69).

        The message is secret-redacted; ``display_message`` is safe to
        show; ``field_key`` names the offending settings row.
        """
        _require_parity()
        if not self._ctx:
            return None
        ptr = self._lib.tts_get_last_error_detail_json(self._ctx)
        if not ptr:
            return None
        try:
            raw = ctypes.cast(ptr, ctypes.c_char_p).value
            if not raw:
                return None
            return ErrorDetail._from_json(raw.decode("utf-8", "replace"))
        except (ValueError, json.JSONDecodeError):
            return None
        finally:
            self._lib.tts_free_string(ptr)

    def check_credentials(self) -> CredentialCheckResult:
        """Tri-state credential check (GH #69).

        Static voice catalogs answer ``unverified`` — enumerating them
        proves nothing about the key. A failed check (missing field,
        unreachable provider) returns ``status="error"`` with the
        structured :attr:`CredentialCheckResult.error`.
        """
        _require_parity()
        if not self._ctx:
            return CredentialCheckResult(
                status="error",
                error=ErrorDetail(
                    code=0, code_name="Unknown", message="client closed",
                    display_message="", engine_id="", field_key="",
                ),
            )
        rc = int(self._lib.tts_check_credentials(self._ctx))
        if rc == 1:
            return CredentialCheckResult(status=CredentialStatus.VERIFIED)
        if rc == 0:
            return CredentialCheckResult(status=CredentialStatus.REJECTED)
        if rc == 2:
            return CredentialCheckResult(status=CredentialStatus.UNVERIFIED)
        return CredentialCheckResult(
            status="error", error=self.get_last_error_detail()
        )

    # --- engine-agnostic local-model management (#102) -----------------

    @classmethod
    def _read_models_json(cls, ptr, what: str):
        """Read, parse and free an owned JSON payload."""
        lib = _load_lib()
        if not ptr:
            # NULL carries a structured reason (ModelNotFound, …) —
            # attach it like the install path does
            detail = cls.get_global_last_error_detail()
            raise TTSError(
                f"{what} failed: {detail.message if detail and detail.message else 'null'}",
                detail,
            )
        try:
            raw = ctypes.cast(ptr, ctypes.c_char_p).value
            return json.loads(raw.decode("utf-8", "replace")) if raw else None
        except json.JSONDecodeError as e:
            raise TTSError(f"{what} JSON failed to parse: {e}") from e
        finally:
            lib.tts_free_string(ptr)

    @classmethod
    def local_models(cls, engine_id: Optional[str] = None) -> List[LocalModel]:
        """The local-model catalogue (every compiled-in engine when
        ``engine_id`` is None). An empty list is success."""
        _require_models_abi()
        lib = _load_lib()
        ptr = lib.tts_models_json(engine_id.encode() if engine_id else None)
        parsed = cls._read_models_json(ptr, "tts_models_json")
        if not isinstance(parsed, list):
            raise TTSError("tts_models_json returned unparseable JSON")
        return [_model_from_json(m) for m in parsed]

    @classmethod
    def local_model(cls, engine_id: Optional[str], model_id: str) -> LocalModel:
        """One catalogue entry; ``TTSError`` (ModelNotFound) when absent."""
        _require_models_abi()
        lib = _load_lib()
        ptr = lib.tts_model_info_json(
            engine_id.encode() if engine_id else None, model_id.encode()
        )
        parsed = cls._read_models_json(ptr, "tts_model_info_json")
        if not isinstance(parsed, dict):
            raise TTSError("tts_model_info_json returned unparseable JSON")
        return _model_from_json(parsed)

    @classmethod
    def search_models(cls, query: str, limit: int = 50) -> List[LocalModel]:
        """Case-insensitive substring search across every catalogue."""
        _require_models_abi()
        lib = _load_lib()
        ptr = lib.tts_search_models_json(query.encode(), limit)
        parsed = cls._read_models_json(ptr, "tts_search_models_json")
        if not isinstance(parsed, list):
            raise TTSError("tts_search_models_json returned unparseable JSON")
        return [_model_from_json(m) for m in parsed]

    @classmethod
    def models_dir(cls, engine_id: str) -> str:
        """The engine's models directory (``TTS_MODELS_DIR`` honored)."""
        _require_models_abi()
        lib = _load_lib()
        ptr = lib.tts_models_dir(engine_id.encode())
        if not ptr:
            detail = cls.get_global_last_error_detail()
            raise TTSError(
                "tts_models_dir failed: "
                f"{detail.message if detail and detail.message else 'null'}",
                detail,
            )
        try:
            return ctypes.cast(ptr, ctypes.c_char_p).value.decode("utf-8", "replace")
        finally:
            lib.tts_free_string(ptr)

    @classmethod
    def installed_voices(cls) -> List[InstalledVoice]:
        """The ctx-free installed-voice catalogue (no credentials)."""
        _require_models_abi()
        lib = _load_lib()
        ptr = lib.tts_installed_voice_catalog_json()
        parsed = cls._read_models_json(ptr, "tts_installed_voice_catalog_json")
        if not isinstance(parsed, list):
            raise TTSError("tts_installed_voice_catalog_json returned unparseable JSON")
        return [
            InstalledVoice(
                engine=str(v.get("engine", "")),
                model=str(v.get("model", "")),
                voice=str(v.get("voice", "")),
                name=str(v.get("name", "")),
                languages=[
                    (str(l.get("bcp47", "")), str(l.get("display", "")))
                    for l in (v.get("languages") or [])
                ],
            )
            for v in parsed
        ]

    @classmethod
    def install_model(
        cls,
        engine_id: str,
        model_id: str,
        progress: Optional[Callable[[float, str], None]] = None,
        cancelled: Optional[Callable[[], bool]] = None,
    ) -> None:
        """Install a model (synchronous; callbacks fire on this thread).

        Raises ``TTSError`` (network / checksum / insufficient disk /
        install-in-progress / cancelled) with the structured detail.
        """
        _require_models_abi()
        lib = _load_lib()
        # strong refs so the GC cannot collect the trampolines mid-call
        progress_ref = (
            INSTALL_PROGRESS_CB(lambda frac, stage, _ud: progress(frac, stage.decode("utf-8", "replace")))
            if progress
            else None
        )
        cancel_ref = INSTALL_CANCEL_CB(lambda _ud: bool(cancelled())) if cancelled else None
        # ctypes typed-callback args reject None — a default-constructed
        # CFUNCTYPE instance IS the null function pointer
        ok = lib.tts_model_install(
            engine_id.encode(),
            model_id.encode(),
            progress_ref if progress_ref is not None else INSTALL_PROGRESS_CB(),
            cancel_ref if cancel_ref is not None else INSTALL_CANCEL_CB(),
            None,
        )
        if not ok:
            detail = cls.get_global_last_error_detail()
            raise TTSError(
                f"installing '{model_id}' failed: "
                f"{detail.message if detail and detail.message else 'unknown error'}",
                detail,
            )

    @classmethod
    def adopt_model(cls, engine_id: str, model_id: str) -> None:
        """Adopt an EXISTING model directory at the engine's
        ``models_dir/<model_id>`` as installed (#106): validates the
        files and writes the neutral manifest. For migrating an app's
        own model layout — move the verified files into place first."""
        _require_models_abi()
        lib = _load_lib()
        if not lib.tts_model_adopt(engine_id.encode(), model_id.encode()):
            detail = cls.get_global_last_error_detail()
            raise TTSError(
                f"adopting '{model_id}' failed: "
                f"{detail.message if detail and detail.message else 'unknown error'}",
                detail,
            )

    @classmethod
    def uninstall_model(cls, engine_id: str, model_id: str) -> None:
        """Remove an installed model (files + `.installed` manifest)."""
        _require_models_abi()
        lib = _load_lib()
        if not lib.tts_model_uninstall(engine_id.encode(), model_id.encode()):
            detail = cls.get_global_last_error_detail()
            raise TTSError(
                f"uninstalling '{model_id}' failed: "
                f"{detail.message if detail and detail.message else 'unknown error'}",
                detail,
            )

    @classmethod
    def for_model(cls, engine_id: str, model_id: str) -> "TTSClient":
        """Create a client for a catalogued model (the credentials
        format stays private to the native layer — #102 F5)."""
        _require_models_abi()
        lib = _load_lib()
        ctx = lib.tts_create_for_model(engine_id.encode(), model_id.encode())
        if not ctx:
            detail = cls.get_global_last_error_detail()
            message = (detail.message if detail and detail.message else None) or (
                f"tts_create_for_model('{engine_id}', '{model_id}') returned null"
            )
            raise TTSError(message, detail)
        client = cls.__new__(cls)
        client._lib = lib
        client._ctx = ctx
        client._audio_cb_ref = None
        client._boundary_cb_ref = None
        client._start_cb_ref = None
        client._end_cb_ref = None
        client._error_cb_ref = None
        client._mark_cb_ref = None
        client._viseme_cb_ref = None
        return client

    # --- engine setup schema (GH #68) -----------------------------------

    @classmethod
    def engine_setups(cls) -> List[EngineSetup]:
        """Typed setup schema for every engine compiled into this build.

        Fields carry kinds (secret / filePath / directoryPath / url /
        choice / number / text), required flags, defaults and choices —
        render settings UIs without a provider switch. Unknown kinds
        from newer native builds degrade to ``"text"``.
        """
        _require_parity()
        lib = _load_lib()
        ptr = lib.tts_get_engine_setups_json()
        if not ptr:
            raise TTSError("tts_get_engine_setups_json returned null")
        try:
            raw = ctypes.cast(ptr, ctypes.c_char_p).value
            parsed = json.loads(raw.decode("utf-8", "replace")) if raw else None
        except json.JSONDecodeError as e:
            raise TTSError(f"engine setup JSON failed to parse: {e}") from e
        finally:
            lib.tts_free_string(ptr)
        if not isinstance(parsed, list):
            raise TTSError("tts_get_engine_setups_json returned unparseable JSON")

        known_kinds = {
            "secret",
            "filePath",
            "directoryPath",
            "url",
            "choice",
            "number",
            "text",
        }
        setups: List[EngineSetup] = []
        for s in parsed or []:
            caps = s.get("capabilities") or {}
            setups.append(
                EngineSetup(
                    id=str(s.get("id", "")),
                    name=str(s.get("name", "")),
                    needs_credentials=bool(s.get("needsCredentials", False)),
                    fields=[
                        SetupField(
                            key=str(f.get("key", "")),
                            label=str(f.get("label", "")),
                            kind=f.get("kind") if f.get("kind") in known_kinds else "text",
                            required=bool(f.get("required", False)),
                            default_value=f.get("defaultValue"),
                            choices=[str(c) for c in (f.get("choices") or [])],
                            placeholder=f.get("placeholder"),
                            help_text=f.get("helpText"),
                        )
                        for f in (s.get("fields") or [])
                    ],
                    capabilities=EngineCapabilities(
                        supports_rate=bool(caps.get("supportsRate", False)),
                        supports_pitch=bool(caps.get("supportsPitch", False)),
                        supports_volume=bool(caps.get("supportsVolume", False)),
                        supports_word_timing=bool(caps.get("supportsWordTiming", False)),
                        supports_ssml=bool(caps.get("supportsSsml", False)),
                        supports_streaming=bool(caps.get("supportsStreaming", False)),
                        requires_internet=bool(caps.get("requiresInternet", False)),
                        static_voice_catalog=bool(caps.get("staticVoiceCatalog", False)),
                        notes=caps.get("notes"),
                    ),
                    required_any=[
                        [str(k) for k in group] for group in (s.get("requiredAny") or [])
                    ],
                )
            )
        return setups

    @classmethod
    def engine_setup(cls, engine_id: str) -> Optional[EngineSetup]:
        """The setup schema for one engine id, or None when unknown."""
        for setup in cls.engine_setups():
            if setup.id == engine_id:
                return setup
        return None

    # --- internal --------------------------------------------------------

    def _error(self, fallback: str) -> TTSError:
        """Build a TTSError carrying the structured detail (GH #69)."""
        detail = self.get_last_error_detail()
        message = (detail.message if detail and detail.message else None) or (
            self.get_last_error() or fallback
        )
        return TTSError(message, detail)

    @classmethod
    def get_global_last_error(cls) -> Optional[str]:
        """Global last error (used when no context exists, e.g. tts_create)."""
        ptr = _load_lib().tts_get_last_error(None)
        return ptr.decode() if ptr else None

    @classmethod
    def get_global_last_error_code(cls) -> int:
        """Stable code of the global (create-time) error (GH #69)."""
        return int(_load_lib().tts_get_last_error_code(None))

    @classmethod
    def get_global_last_error_detail(cls) -> Optional[ErrorDetail]:
        """Structured detail of the global error, or None (GH #69)."""
        lib = _load_lib()
        ptr = lib.tts_get_last_error_detail_json(None)
        if not ptr:
            return None
        try:
            raw = ctypes.cast(ptr, ctypes.c_char_p).value
            if not raw:
                return None
            return ErrorDetail._from_json(raw.decode("utf-8", "replace"))
        except (ValueError, json.JSONDecodeError):
            return None
        finally:
            lib.tts_free_string(ptr)


# ---------------------------------------------------------------------------
# Drop-in for the pure-Python tts-wrapper package
# ---------------------------------------------------------------------------

try:
    # Optional dependency: the pure-Python `tts-wrapper` package on PyPI.
    # When present, we expose RustTtsClient that subclasses its TTSClient so
    # projects using tts-wrapper can swap backends with one import change.
    from tts_wrapper.tts import TTSClient as _AbstractTtsClient  # type: ignore
    from tts_wrapper.engines.exceptions import TTSError as _AbstractTTSError  # type: ignore

    _HAS_PURE_PYTHON_TTS = True
except ImportError:  # pragma: no cover
    _HAS_PURE_PYTHON_TTS = False
    _AbstractTtsClient = None  # type: ignore
    _AbstractTTSError = TTSError  # type: ignore


if _HAS_PURE_PYTHON_TTS:

    class RustTtsClient(_AbstractTtsClient):  # type: ignore[misc, valid-type]
        """Drop-in replacement for `tts_wrapper.tts.TTSClient`.

        Subclasses the pure-Python ``tts-wrapper`` interface and routes every
        method to the native Rust backend. Existing code that consumes
        ``tts_wrapper.tts.TTSClient`` can switch backends with::

            # before
            from tts_wrapper import WatsonTTSClient
            client = WatsonTTSClient(credentials=...)

            # after — same surface, Rust backend underneath
            from rust_tts_wrapper import RustTtsClient
            client = RustTtsClient("watson", credentials=...)
        """

        def __init__(self, engine_id: str = "system", credentials: Optional[dict] = None):
            super().__init__()
            self._engine_id = engine_id
            self._native = TTSClient(engine_id, credentials)
            self._credentials = credentials or {}

        # The abstract base requires concrete engines to implement these
        # surface methods; we delegate to the native client.

        def get_voices(self):
            return [
                {
                    "id": v.id,
                    "name": v.name,
                    "language_codes": [{"bcp47": v.language, "iso639_3": v.language.split("-")[0], "display": v.language}],
                    "gender": v.gender,
                    "provider": v.engine,
                }
                for v in self._native.get_voices()
            ]

        def synth_to_bytes(self, text: str, **kwargs) -> bytes:
            voice = kwargs.get("voice")
            if voice:
                self._native.set_voice(voice)
            if "rate" in kwargs:
                self._native.set_rate(float(kwargs["rate"]))
            if "pitch" in kwargs:
                self._native.set_pitch(float(kwargs["pitch"]))
            if "volume" in kwargs:
                self._native.set_volume(float(kwargs["volume"]))
            return self._native.synth_to_bytes(text)

        def speak(self, text: str, **kwargs) -> None:
            voice = kwargs.get("voice")
            if voice:
                self._native.set_voice(voice)
            if "rate" in kwargs:
                self._native.set_rate(float(kwargs["rate"]))
            if "pitch" in kwargs:
                self._native.set_pitch(float(kwargs["pitch"]))
            if "volume" in kwargs:
                self._native.set_volume(float(kwargs["volume"]))
            self._native.speak_sync(text)

        def speak_streamed(self, text: str, callback=None, **kwargs) -> None:
            if callback is not None:
                self._native.on_boundary(callback)
            try:
                self.speak(text, **kwargs)
            finally:
                if callback is not None:
                    self._native.on_boundary(None)

        def stop(self) -> None:
            self._native.stop()

        def pause(self) -> None:
            self._native.pause()

        def resume(self) -> None:
            self._native.resume()

        def close(self) -> None:
            self._native.close()


# ---------------------------------------------------------------------------
# Voice cloning (tts_clone_* ABI)
# ---------------------------------------------------------------------------


@dataclass(frozen=True)
class ClonedVoiceHandle:
    """A voice enrolled with a cloning engine.

    ``voice_id`` is an ordinary voice string: pass it to
    :meth:`TTSClient.set_voice` (on a client created with the same engine
    and credentials) to speak with the cloned voice. ``model`` is set when
    the provider binds voices to a specific model.
    """

    engine: str
    voice_id: str
    model: Optional[str] = None


@dataclass(frozen=True)
class CloneConsentSpec:
    """The consent gate some engines impose before enrolment (Google
    Instant Custom Voice, Azure Personal Voice): the exact ``script`` the
    user must record, its ``locale``, and the extra ``metadata_keys`` the
    enrolment request must carry."""

    script: str
    locale: str
    metadata_keys: List[str] = field(default_factory=list)


@dataclass(frozen=True)
class CloneOutcome:
    """Result of an enrolment attempt or poll. Exactly one of ``handle``
    (ready to speak with) and ``job_id`` (still enrolling; poll again) is
    set."""

    handle: Optional[ClonedVoiceHandle] = None
    job_id: Optional[str] = None

    @property
    def ready(self) -> bool:
        return self.handle is not None


def _clone_call(ptr, what: str):
    """Copy + free an owned clone-ABI JSON string; ``{"error": ...}``
    becomes :class:`TTSError` (including builds without the ``cloning``
    feature, which answer every clone call that way)."""
    lib = _load_lib()
    if not ptr:
        raise TTSError(f"{what} returned null")
    try:
        raw = ctypes.cast(ptr, ctypes.c_char_p).value
        parsed = json.loads(raw.decode("utf-8", "replace")) if raw else None
    except json.JSONDecodeError as e:
        raise TTSError(f"{what} JSON failed to parse: {e}") from e
    finally:
        lib.tts_free_string(ptr)
    if isinstance(parsed, dict) and isinstance(parsed.get("error"), str):
        raise TTSError(parsed["error"])
    return parsed


def _credentials_json(credentials: Optional[Dict[str, str]]) -> bytes:
    return json.dumps(credentials or {}).encode("utf-8")


def _parse_clone_outcome(parsed, what: str) -> CloneOutcome:
    if isinstance(parsed, dict):
        handle = parsed.get("handle")
        if isinstance(handle, dict):
            return CloneOutcome(
                handle=ClonedVoiceHandle(
                    engine=str(handle.get("engine", "")),
                    voice_id=str(handle.get("voice_id", "")),
                    model=handle.get("model") or None,
                )
            )
        job_id = parsed.get("jobId")
        if isinstance(job_id, str):
            return CloneOutcome(job_id=job_id)
    raise TTSError(f"{what}: unexpected response shape")


class VoiceCloner:
    """Voice enrolment over the ``tts_clone_*`` ABI: bank a voice once
    with a cloning-capable engine, then speak with it through the ordinary
    :class:`TTSClient` surface using the returned handle's ``voice_id``."""

    @staticmethod
    def cloning_engines() -> List[str]:
        """Engine ids whose cloners this native build compiled in."""
        _require_clone_abi()
        lib = _load_lib()
        parsed = _clone_call(lib.tts_cloning_engines(), "tts_cloning_engines")
        if not isinstance(parsed, list):
            raise TTSError("tts_cloning_engines returned unparseable JSON")
        return [str(e) for e in parsed]

    @staticmethod
    def clone_consent_spec(
        engine_id: str, credentials: Optional[Dict[str, str]] = None
    ) -> Optional[CloneConsentSpec]:
        """The consent script ``engine_id`` needs recorded before
        enrolment, or ``None`` when the engine enrolls instantly. Ask this
        before recording anything."""
        _require_clone_abi()
        lib = _load_lib()
        parsed = _clone_call(
            lib.tts_clone_consent_spec(
                engine_id.encode("utf-8"), _credentials_json(credentials)
            ),
            "tts_clone_consent_spec",
        )
        if parsed is None:
            return None
        if not isinstance(parsed, dict):
            raise TTSError("tts_clone_consent_spec returned unparseable JSON")
        keys = parsed.get("metadataKeys") or []
        return CloneConsentSpec(
            script=str(parsed.get("script", "")),
            locale=str(parsed.get("locale", "")),
            metadata_keys=[str(k) for k in keys],
        )

    @staticmethod
    def clone_voice(
        engine_id: str,
        credentials: Optional[Dict[str, str]],
        name: str,
        source: str,
        language: Optional[str] = None,
        transcript: Optional[str] = None,
        consent_file: Optional[str] = None,
        consent_metadata: Optional[Dict[str, str]] = None,
    ) -> CloneOutcome:
        """Enroll a voice. ``source`` is a reference recording path (or an
        Apple Personal Voice "Recordings" zip); ``transcript`` is its exact
        words when known. Consent-gated engines additionally need
        ``consent_file`` (a recording of the script from
        :meth:`clone_consent_spec`) and its metadata."""
        _require_clone_abi()
        lib = _load_lib()
        request = {
            "name": name,
            "source": source,
            "language": language,
            "transcript": transcript,
            "consentFile": consent_file,
            "consentMetadata": consent_metadata,
        }
        parsed = _clone_call(
            lib.tts_clone_voice(
                engine_id.encode("utf-8"),
                _credentials_json(credentials),
                json.dumps(request).encode("utf-8"),
            ),
            "tts_clone_voice",
        )
        return _parse_clone_outcome(parsed, "tts_clone_voice")

    @staticmethod
    def poll_clone(
        engine_id: str, credentials: Optional[Dict[str, str]], job_id: str
    ) -> CloneOutcome:
        """Poll an async enrolment (e.g. Azure) until it resolves."""
        _require_clone_abi()
        lib = _load_lib()
        parsed = _clone_call(
            lib.tts_poll_clone(
                engine_id.encode("utf-8"),
                _credentials_json(credentials),
                job_id.encode("utf-8"),
            ),
            "tts_poll_clone",
        )
        return _parse_clone_outcome(parsed, "tts_poll_clone")

    @staticmethod
    def delete_clone(
        engine_id: str,
        credentials: Optional[Dict[str, str]],
        handle: ClonedVoiceHandle,
    ) -> None:
        """Delete an enrolled voice at the provider (quota hygiene)."""
        _require_clone_abi()
        lib = _load_lib()
        handle_json = json.dumps(
            {
                "engine": handle.engine,
                "voice_id": handle.voice_id,
                "model": handle.model,
            }
        ).encode("utf-8")
        _clone_call(
            lib.tts_delete_clone(
                engine_id.encode("utf-8"),
                _credentials_json(credentials),
                handle_json,
            ),
            "tts_delete_clone",
        )


# ---------------------------------------------------------------------------
# Backwards-compatible module-level helper
# ---------------------------------------------------------------------------


def list_engines() -> int:
    """Number of engines available.

    Deprecated: prefer :meth:`TTSClient.list_engines` which returns the full
    list of engine descriptors. Kept for backwards compatibility with
    earlier versions of this module.
    """
    return TTSClient.engine_count()
