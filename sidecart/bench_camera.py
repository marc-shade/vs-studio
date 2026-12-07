"""One bounded camera exposure per remote fault, outside the serial loop."""
from concurrent.futures import ThreadPoolExecutor
import subprocess
import time


class BenchCamera:
    def __init__(self, device, directory, log):
        self.device = device
        self.directory = directory
        self.log = log
        self.worker = ThreadPoolExecutor(max_workers=1)
        self.future = None
        self.path = None

    def trigger(self, reason, token):
        self.collect()
        if self.future:
            self.log.event("camera_busy", reason=reason, id=token, path=str(self.path))
            return
        self.path = self.directory / f"fault-{time.time_ns()}.jpg"
        self.log.event("camera_start", reason=reason, id=token, path=str(self.path))
        self.future = self.worker.submit(self.capture, self.path)

    def capture(self, path):
        subprocess.run(["ffmpeg", "-nostdin", "-n", "-hide_banner", "-loglevel", "error",
                        "-f", "v4l2", "-input_format", "yuyv422", "-video_size", "1280x720",
                        "-framerate", "15", "-i", self.device, "-vf", r"select=eq(n\,8)",
                        "-frames:v", "1", "-threads", "1", str(path)], check=True,
                       stderr=subprocess.PIPE, timeout=8)
        if not path.is_file() or not path.stat().st_size:
            raise OSError("no frame saved")

    def collect(self):
        if self.future and self.future.done():
            try:
                self.future.result()
            except subprocess.CalledProcessError as exc:
                self.log.event("camera_error", path=str(self.path), detail=exc.stderr.decode(errors="replace"))
            except (OSError, subprocess.TimeoutExpired) as exc:
                self.log.event("camera_error", path=str(self.path), detail=str(exc))
            else:
                self.log.event("camera_saved", path=str(self.path))
            self.future = None

    def close(self):
        self.worker.shutdown(wait=True)
        self.collect()
