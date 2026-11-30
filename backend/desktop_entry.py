"""Bundled local API. Parent stdin closes when the desktop process exits."""

import argparse
import multiprocessing
import os
import socket
import threading

import uvicorn


def listen(port_file):
    """Binds a local port the OS picks and only then publishes it to `port_file`: no other program can take the port
    between choosing it and serving on it, so the desktop never sends its token to an impostor."""
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
        # Windows otherwise lets another program bind the same port with SO_REUSEADDR.
        listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
    listener.bind(("127.0.0.1", 0))
    partial = port_file + ".partial"
    with open(partial, "w", encoding="ascii") as file:
        file.write(str(listener.getsockname()[1]))
    os.replace(partial, port_file)
    return listener


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--port-file", help="Serve on a free port and write its number here (the desktop app).")
    parser.add_argument("--parent-watch", action="store_true")
    parser.add_argument("--mcp-workspace")
    args = parser.parse_args()
    if args.mcp_workspace:
        from macbot.workspace_server import run
        run(args.mcp_workspace)
        return
    if not os.environ.get("MACBOT_TOKEN"):
        raise SystemExit("MACBOT_TOKEN is required")
    # Initialise core numerical libraries before worker threads start.
    import numpy  # noqa: F401
    import torch  # noqa: F401

    from macbot.api import app

    sockets = [listen(args.port_file)] if args.port_file else None
    # Port 0 with a socket makes uvicorn log the port it really serves on.
    server = uvicorn.Server(uvicorn.Config(app, host="127.0.0.1", port=0 if sockets else args.port, log_level="info"))
    if args.parent_watch:

        def watch():
            try:
                from macbot.lifecycle import parent_signal
                parent_signal()
            finally:
                server.should_exit = True

        threading.Thread(target=watch, daemon=True, name="desktop-parent").start()
    server.run(sockets=sockets)


if __name__ == "__main__":
    multiprocessing.freeze_support()
    main()
