"""The dispatcher daemon's wake-up: the FIFO `dispatcher.wake` beside the store. `send` writes one byte to it; the
daemon's `Listener.wait` ends at the first unread byte or at its timeout, so a byte sent during a pass ends the next
wait at once."""
import errno
import os
import select
import stat
from pathlib import Path


# The wait of a daemon whose pass found the lock held while a turn's end notice is due.
RETRY_S = 1


def path(cfg):
    return Path(cfg['db']).with_name('dispatcher.wake')


def send(cfg):
    """Write one wake byte. True when a daemon listens, False when none does (no FIFO, or no reader on it)."""
    try:
        fd = os.open(path(cfg), os.O_WRONLY | os.O_NONBLOCK)
    except FileNotFoundError:
        return False
    except OSError as e:
        if e.errno == errno.ENXIO:
            return False
        raise
    try:
        if not stat.S_ISFIFO(os.fstat(fd).st_mode):
            raise OSError(f'{path(cfg)} is not a FIFO')
        os.write(fd, b'\n')
    except BlockingIOError:
        pass  # a full pipe already holds unread wake bytes
    finally:
        os.close(fd)
    return True


class Listener:
    """The daemon's end of the FIFO, which it makes when missing."""

    def __init__(self, cfg):
        fifo = path(cfg)
        try:
            os.mkfifo(fifo, 0o600)
        except FileExistsError:
            if not stat.S_ISFIFO(os.stat(fifo).st_mode):
                raise OSError(f'{fifo} exists and is not a FIFO') from None
        self._read = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
        # A writer of its own: without one a FIFO a sender closed reads as EOF, which select reports ready forever.
        self._hold = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)

    def wait(self, timeout):
        """Block until a wake byte arrives or `timeout` seconds pass, then drain every unread byte. True when woken."""
        ready, _, _ = select.select([self._read], [], [], timeout)
        if not ready:
            return False
        try:
            while os.read(self._read, 4096):
                pass
        except BlockingIOError:
            pass
        return True

    def close(self):
        os.close(self._hold)
        os.close(self._read)

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
