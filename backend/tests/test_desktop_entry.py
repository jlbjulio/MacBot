import socket

import desktop_entry


def test_the_backend_publishes_a_port_it_already_holds(tmp_path):
    port_file = tmp_path / "backend.port"
    listener = desktop_entry.listen(str(port_file))
    try:
        port = int(port_file.read_text(encoding="ascii"))
        assert listener.getsockname() == ("127.0.0.1", port)
        # Nobody else can take the published port between choosing it and serving on it.
        with socket.socket() as other:
            # SO_REUSEADDR is how another program on Windows would share a port not bound exclusively.
            other.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
            try:
                other.bind(("127.0.0.1", port))
                taken = False
            except OSError:
                taken = True
        assert taken
    finally:
        listener.close()
