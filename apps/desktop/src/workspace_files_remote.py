"""Read a bounded directory snapshot or file preview on the enrolled Linux host."""

import json
import os
import stat
import sys


DIRECTORY_FLAGS = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_NONBLOCK
FILE_FLAGS = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
HEADER = b"KAGENTFILES\0"


def absolute_path(path):
    if path in ("", "~") or path.startswith("~/"):
        home = os.path.realpath(os.path.expanduser("~"))
        path = os.path.join(home, path[2:].lstrip("/"))
    if not path.startswith("/"):
        raise ValueError("请输入服务器的绝对路径，或从 ~ 开始。")
    return "/" + os.path.normpath(path).lstrip("/")


def open_directory(path):
    current = os.open("/", DIRECTORY_FLAGS)
    try:
        for part in path.split("/"):
            if part:
                following = os.open(part, DIRECTORY_FLAGS, dir_fd=current)
                os.close(current)
                current = following
    except OSError:
        os.close(current)
        raise
    return current


def list_directory(path, limit):
    directory = open_directory(path)
    entries = []
    truncated = False
    try:
        with os.scandir(directory) as items:
            for index, item in enumerate(items):
                if index == limit:
                    truncated = True
                    break
                try:
                    item.name.encode("utf-8")
                except UnicodeError:
                    truncated = True
                    continue
                kind, size, modified = "other", None, None
                try:
                    meta = item.stat(follow_symlinks=False)
                except OSError:
                    pass
                else:
                    if stat.S_ISDIR(meta.st_mode):
                        kind = "directory"
                    elif stat.S_ISREG(meta.st_mode):
                        kind, size = "file", meta.st_size
                    modified = meta.st_mtime_ns // 1_000_000
                entries.append(dict(name=item.name, kind=kind, size=size, modified=modified))
    finally:
        os.close(directory)
    parent = os.path.dirname(path) if path != "/" else None
    return json.dumps(
        dict(path=path, parent=parent, entries=entries, truncated=truncated),
        ensure_ascii=False,
        separators=(",", ":"),
    ).encode("utf-8")


def raster_header(head):
    return head.startswith((b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff", b"GIF87a", b"GIF89a")) or (
        head.startswith(b"RIFF") and head[8:12] == b"WEBP"
    )


def preview_file(path, text_limit, image_limit):
    parent, name = os.path.split(path)
    if not name:
        raise ValueError("请选择要预览的文件。")
    directory = open_directory(parent)
    try:
        initial = os.stat(name, dir_fd=directory, follow_symlinks=False)
        if not stat.S_ISREG(initial.st_mode):
            raise ValueError("请选择可预览的普通文件。")
        file = os.open(name, FILE_FLAGS, dir_fd=directory)
        with os.fdopen(file, "rb") as stream:
            opened = os.fstat(stream.fileno())
            if not stat.S_ISREG(opened.st_mode) or (initial.st_dev, initial.st_ino) != (
                opened.st_dev,
                opened.st_ino,
            ):
                raise ValueError("文件已发生变化，请重试。")
            head = stream.read(12)
            limit = image_limit if raster_header(head) else text_limit
            return head + stream.read(limit + 1 - len(head))
    finally:
        os.close(directory)


def main():
    action, path, entry_limit, text_limit, image_limit = sys.argv[1:]
    try:
        path = absolute_path(path)
        if action == "list":
            response = list_directory(path, int(entry_limit))
        elif action == "preview":
            response = preview_file(path, int(text_limit), int(image_limit))
        else:
            raise ValueError("不支持的文件操作。")
    except OSError as error:
        sys.exit("无法读取服务器文件或目录：" + (error.strerror or str(error)))
    except ValueError as error:
        sys.exit(str(error))
    sys.stdout.buffer.write(HEADER)
    sys.stdout.buffer.write(response)


if __name__ == "__main__":
    main()
