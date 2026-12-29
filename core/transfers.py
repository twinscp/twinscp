from collections import deque
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from threading import Lock
from time import monotonic

from core.sftp_client import Files


def copy_batch(client, remote, src, dst, names, progress):
    """Expand directories on workers and submit children only after mkdir succeeds."""
    local = Files()
    pending = deque((src, dst, name) for name in names)
    batch = len(names) > 1
    lock = Lock()
    copied = completed = last = 0

    def copy(job):
        base, folder, name = job

        def execute(channel):
            nonlocal completed
            reader, writer = (Files(channel), local) if remote else (local, Files(channel))
            path, target = reader.join(base, name), writer.join(folder, name)
            previous = 0

            def report(name, size, total):
                nonlocal last, previous, copied
                with lock:
                    copied += size - previous
                    previous = size
                    now = monotonic()
                    if now - last >= 0.1 or (not batch and size == total):
                        if batch:
                            progress(f"Готово файлов: {completed}", copied, None)
                        else:
                            progress(name, size, total)
                        last = now

            children = reader.copy_entry(path, writer, target, report)
            if children is None:
                with lock:
                    completed += 1
            return children
        return client.run(execute, transfer=True)

    running = set()
    with ThreadPoolExecutor(max_workers=client.transfer_workers,
                            thread_name_prefix="twinscp-copy") as workers:
        while pending or running:
            while pending and len(running) < client.transfer_workers:
                running.add(workers.submit(copy, pending.popleft()))
            done, running = wait(running, return_when=FIRST_COMPLETED)
            for future in done:
                children = future.result()
                if children:
                    batch = True
                    pending.extend(children)
