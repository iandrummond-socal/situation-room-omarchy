"""The room's bounded caller for the local frame broker; every failure refuses the tool.

POSIX (the Linux port): the broker is the Windows frame's AF_PIPE service and has no Linux side yet, so every call answers
FrameNotOnThisPlatform (status 501) by name, before any file or socket is touched. The state dir comes from room.platform.
"""
import json
import multiprocessing.connection
import pathlib

from . import platform

POSIX_REFUSAL = ("the frame broker is a Windows named-pipe service (\\\\.\\pipe\\tsar-frame-*); "
                 "on Linux tsar-frame has no broker, so frame control is not available")


class FrameUnavailable(ValueError):
    status = 503


class FrameNotOnThisPlatform(FrameUnavailable):
    """The broker call asked for on a system where the broker does not exist. Answers 501."""
    status = 501


class FrameClient:
    def __init__(self, state=None, timeout=3):
        self.state = pathlib.Path(state) if state else platform.frame_state_root()
        self.timeout = timeout

    def call(self, request):
        if not platform.IS_WINDOWS:
            raise FrameNotOnThisPlatform(POSIX_REFUSAL)
        try:
            instance = json.loads((self.state / "instance.json").read_text(encoding="utf-8"))
            broker = instance["broker"]
            address, key = broker["address"], bytes.fromhex(broker["key"])
            if not address.startswith(r"\\.\pipe\tsar-frame-") or len(key) != 32:
                raise ValueError("invalid frame broker identity")
            with multiprocessing.connection.Client(address, family="AF_PIPE", authkey=key) as conn:
                conn.send(request)
                if not conn.poll(self.timeout):
                    raise FrameUnavailable("frame broker timed out")
                response = conn.recv()
        except (OSError, EOFError, KeyError, TypeError, ValueError) as e:
            raise FrameUnavailable(f"frame broker unavailable: {e}") from e
        if not isinstance(response, dict):
            raise FrameUnavailable("frame broker returned an invalid reply")
        if response.get("ok") is not True:
            raise FrameUnavailable(str(response.get("error", "frame broker refused the operation")))
        if not isinstance(response.get("result"), dict):
            raise FrameUnavailable("frame broker returned no result")
        return response["result"]
