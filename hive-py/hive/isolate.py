"""The exec shim of an isolated head: no_new_privs plus a Landlock ruleset that refuses listing the workspaces root.

`python3 -I isolate.py --root ROOT --own DIR [--workdir DIR] -- ARGV...` sets no_new_privs, restricts itself with a
ruleset handling LANDLOCK_ACCESS_FS_READ_DIR only and execs ARGV. Listing stays granted beneath every directory but
ROOT and its ancestors: at each level from `/` down to ROOT the siblings present now, then DIR and the workdir.
Stdlib only and run with `-I`: the head's environment reaches ARGV unchanged.
"""
import ctypes
import errno
import os
import sys
from pathlib import Path

# asm-generic syscall numbers, the same on x86_64 and aarch64.
SYS_LANDLOCK_CREATE_RULESET = 444
SYS_LANDLOCK_ADD_RULE = 445
SYS_LANDLOCK_RESTRICT_SELF = 446
LANDLOCK_CREATE_RULESET_VERSION = 1
LANDLOCK_RULE_PATH_BENEATH = 1
LANDLOCK_ACCESS_FS_READ_DIR = 1 << 3
PR_SET_NO_NEW_PRIVS = 38
# The exit status of a head whose isolation could not be set up; nothing of the head ran.
EXIT_UNISOLATED = 126


class Unavailable(RuntimeError):
    """The kernel offers no Landlock ruleset to this process."""


class RulesetAttr(ctypes.Structure):
    _fields_ = [('handled_access_fs', ctypes.c_uint64)]


class PathBeneathAttr(ctypes.Structure):
    _pack_ = 1
    _fields_ = [('allowed_access', ctypes.c_uint64), ('parent_fd', ctypes.c_int32)]


def _libc():
    libc = ctypes.CDLL(None, use_errno=True)
    libc.syscall.restype = ctypes.c_long
    libc.prctl.restype = ctypes.c_int
    return libc


def _call(fn, *args):
    """fn(*args) as C longs; an OSError with the call's errno when it returns -1."""
    res = fn(*(ctypes.c_long(a) for a in args))
    if res < 0:
        err = ctypes.get_errno()
        raise OSError(err, os.strerror(err))
    return res


def probe():
    """The kernel's Landlock ABI version (1 or later); Unavailable naming the kernel or LSM cause otherwise."""
    if not sys.platform.startswith('linux'):
        raise Unavailable(f'Landlock is a Linux LSM; this host runs {sys.platform}')
    try:
        return _call(_libc().syscall, SYS_LANDLOCK_CREATE_RULESET, 0, 0, LANDLOCK_CREATE_RULESET_VERSION)
    except OSError as e:
        if e.errno == errno.ENOSYS:
            raise Unavailable('the kernel has no Landlock (it needs Linux 5.13 or later built with '
                              'CONFIG_SECURITY_LANDLOCK)') from None
        if e.errno == errno.EOPNOTSUPP:
            raise Unavailable('the kernel has Landlock but it is not enabled: add landlock to the lsm= boot '
                              'parameter (cat /sys/kernel/security/lsm lists the active LSMs)') from None
        raise Unavailable(f'landlock_create_ruleset failed: {e.strerror}') from None


def granted(root, own, workdir=None):
    """The directories an isolated head may list beneath: the siblings, present now, of ROOT and of each of its
    ancestors, then `own` and `workdir`. A directory this process may not list itself adds no siblings."""
    root = Path(os.path.realpath(root))
    chain = [root, *root.parents]
    out = []
    for parent, child in zip(chain[1:], chain):
        try:
            entries = list(os.scandir(parent))
        except PermissionError:
            continue
        out += [Path(e.path) for e in entries
                if e.name != child.name and e.is_dir(follow_symlinks=False)]
    for path in (own, workdir):
        if path is None:
            continue
        path = Path(os.path.realpath(path))
        if path in chain:
            raise ValueError(f'{path} is the workspaces root or one of its ancestors; listing it would undo isolation')
        out.append(path)
    return out


def restrict(dirs):
    """Set no_new_privs and restrict this thread and its future children to listing only beneath `dirs`."""
    libc = _libc()
    attr = RulesetAttr(LANDLOCK_ACCESS_FS_READ_DIR)
    ruleset = _call(libc.syscall, SYS_LANDLOCK_CREATE_RULESET, ctypes.addressof(attr), ctypes.sizeof(attr), 0)
    try:
        for path in dirs:
            try:
                fd = os.open(path, os.O_PATH | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
            except (FileNotFoundError, NotADirectoryError, PermissionError):
                continue  # gone, replaced or closed to this process since it was listed: nothing left to grant
            try:
                rule = PathBeneathAttr(LANDLOCK_ACCESS_FS_READ_DIR, fd)
                _call(libc.syscall, SYS_LANDLOCK_ADD_RULE, ruleset, LANDLOCK_RULE_PATH_BENEATH,
                      ctypes.addressof(rule), 0)
            finally:
                os.close(fd)
        _call(libc.prctl, PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)
        _call(libc.syscall, SYS_LANDLOCK_RESTRICT_SELF, ruleset, 0)
    finally:
        os.close(ruleset)


def command(isolation, workdir, argv):
    """`argv` run through this shim with the job's `isolation` ({root, own}) and the head's `workdir`."""
    return [sys.executable, '-I', str(Path(__file__).resolve()), '--root', isolation['root'],
            '--own', isolation['own'], '--workdir', str(workdir), '--', *argv]


def parse(args):
    """{root, own, workdir, argv} of the shim's command line; ValueError on anything else."""
    opts = {'--root': None, '--own': None, '--workdir': None}
    while args and args[0] != '--':
        if len(args) < 2 or args[0] not in opts:
            raise ValueError(f'unexpected argument {args[0]!r}')
        opts[args[0]], args = args[1], args[2:]
    if not args or len(args) < 2 or opts['--root'] is None or opts['--own'] is None:
        raise ValueError('usage: isolate.py --root ROOT --own DIR [--workdir DIR] -- ARGV...')
    return {'root': opts['--root'], 'own': opts['--own'], 'workdir': opts['--workdir'], 'argv': args[1:]}


def main(args):
    try:
        a = parse(args)
        probe()
        restrict(granted(a['root'], a['own'], a['workdir']))
    except (ValueError, Unavailable, OSError) as e:
        print(f'hive.isolate: the head was not started: {e}', file=sys.stderr)
        return EXIT_UNISOLATED
    try:
        os.execvp(a['argv'][0], a['argv'])
    except OSError as e:
        print(f"hive.isolate: cannot run {a['argv'][0]}: {e}", file=sys.stderr)
        return 127


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
