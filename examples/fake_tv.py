"""A TV that is not there, to work on TVWell without one: it pairs, answers and prints what it gets.

    uv run --with androidtvremote2 examples/fake_tv.py [seconds]

Add `addresses=127.0.0.1` to %LOCALAPPDATA%\\tvwell\\settings.txt so that TVWell finds it. The code is always the same
for the same two certificates; it is printed here, as a TV would show it. TVWell must have made its certificate first
(it does on the first search), because this TV trusts that one only.
"""
import hashlib, os, pathlib, socket, ssl, sys, tempfile, threading, time

from androidtvremote2.certificate_generator import generate_selfsigned_cert
from androidtvremote2.polo_pb2 import OuterMessage
from androidtvremote2.remotemessage_pb2 import RemoteDirection, RemoteKeyCode, RemoteMessage
from cryptography import x509

FOLDER = pathlib.Path(os.environ["LOCALAPPDATA"], "tvwell")
paired = threading.Event()
if "--paired" in sys.argv:
    paired.set()


def say(*words):
    print(*words, flush=True)


def read(stream):
    size = shift = 0
    while True:
        byte = stream.recv(1)
        if not byte:
            raise EOFError
        size |= (byte[0] & 0x7F) << shift
        shift += 7
        if byte[0] < 0x80:
            break
    data = b""
    while len(data) < size:
        part = stream.recv(size - len(data))
        if not part:
            raise EOFError
        data += part
    return data


def write(stream, message):
    data = message.SerializeToString()
    size, head = len(data), b""
    while size > 0x7F:
        head += bytes([size & 0x7F | 0x80])
        size >>= 7
    stream.sendall(head + bytes([size]) + data)


def numbers(der):
    key = x509.load_der_x509_certificate(der).public_key().public_numbers()
    return b"".join(n.to_bytes((n.bit_length() + 7) // 8, "big") for n in (key.n, key.e))


def pairing(stream):
    rest = b"\x12\x34"
    secret = hashlib.sha256(numbers(stream.getpeercert(True)) + numbers(SERVER) + rest).digest()
    while True:
        got = OuterMessage.FromString(read(stream))
        answer = OuterMessage(protocol_version=2, status=OuterMessage.STATUS_OK)
        if got.HasField("pairing_request"):
            say("PAIR", got.pairing_request.client_name)
            answer.pairing_request_ack.server_name = "Fake TV"
        elif got.HasField("options"):
            assert got.options.preferred_role == 1 and got.options.input_encodings[0].symbol_length == 6
            answer.options.preferred_role = 2
        elif got.HasField("configuration"):
            answer.configuration_ack.SetInParent()
            say("CODE", (secret[:1] + rest).hex().upper())
        elif got.HasField("secret"):
            if got.secret.secret != secret:
                answer.status = OuterMessage.STATUS_BAD_SECRET
            else:
                answer.secret_ack.secret = secret
                paired.set()
            say("SECRET", "right" if got.secret.secret == secret else "wrong")
        write(stream, answer)


def remote(stream):
    if not paired.is_set():
        return
    hello = RemoteMessage()
    hello.remote_configure.code1 = 639
    hello.remote_configure.device_info.model = "Fake TV"
    write(stream, hello)
    level, muted, sound = 12, False, 0

    def volume():
        message = RemoteMessage()
        message.remote_set_volume_level.volume_max = 100
        message.remote_set_volume_level.volume_level = level
        message.remote_set_volume_level.volume_muted = muted
        write(stream, message)

    while True:
        got = RemoteMessage.FromString(read(stream))
        answer = RemoteMessage()
        if got.HasField("remote_configure"):
            say("FEATURES", got.remote_configure.code1)
            answer.remote_set_active.SetInParent()
            write(stream, answer)
        elif got.HasField("remote_set_active"):
            answer.remote_start.started = True
            write(stream, answer)
            volume()
            app = RemoteMessage()
            app.remote_ime_key_inject.app_info.counter = 5
            app.remote_ime_key_inject.app_info.app_package = "com.google.android.youtube.tv"
            app.remote_ime_key_inject.text_field_status.counter_field = 7
            write(stream, app)
            ping = RemoteMessage()
            ping.remote_ping_request.val1 = 42
            write(stream, ping)
        elif got.HasField("remote_ping_response"):
            say("PONG", got.remote_ping_response.val1)
        elif got.HasField("remote_key_inject"):
            key = RemoteKeyCode.Name(got.remote_key_inject.key_code)
            say("KEY", key, RemoteDirection.Name(got.remote_key_inject.direction))
            if key == "KEYCODE_SEARCH":
                answer.remote_voice_begin.session_id = 9
                write(stream, answer)
            elif key in ("KEYCODE_VOLUME_UP", "KEYCODE_VOLUME_DOWN"):
                level += 1 if key.endswith("UP") else -1
                volume()
            elif key == "KEYCODE_VOLUME_MUTE":
                muted = not muted
                volume()
        elif got.HasField("remote_ime_batch_edit"):
            edit = got.remote_ime_batch_edit
            field = edit.edit_info[0].text_field_status
            say("TEXT", ascii(field.value), field.start, field.end, "counters", edit.ime_counter, edit.field_counter)
        elif got.HasField("remote_app_link_launch_request"):
            say("APP", got.remote_app_link_launch_request.app_link)
        elif got.HasField("remote_voice_begin"):
            say("VOICE", got.remote_voice_begin.session_id)
        elif got.HasField("remote_voice_payload"):
            sound += len(got.remote_voice_payload.samples)
            assert 8192 <= len(got.remote_voice_payload.samples) <= 20480
        elif got.HasField("remote_voice_end"):
            say("VOICE END", sound, "bytes")


def serve(port, talk):
    listener = socket.create_server(("127.0.0.1", port))
    while True:
        client, _ = listener.accept()
        threading.Thread(target=answer, args=(client, talk, port), daemon=True).start()


def answer(client, talk, port):
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(CERT, KEY)
    context.verify_mode = ssl.CERT_REQUIRED
    context.load_verify_locations(cadata=(FOLDER / "identity.cer").read_bytes())
    try:
        with context.wrap_socket(client, server_side=True) as stream:
            talk(stream)
    except (EOFError, OSError) as error:
        if not isinstance(error, EOFError):
            say("CLOSED", port, error)


where = pathlib.Path(tempfile.gettempdir(), "tvwell-fake-tv")
where.mkdir(exist_ok=True)
CERT, KEY = where / "cert.pem", where / "key.pem"
if not CERT.exists():
    cert, key = generate_selfsigned_cert("fake-tv")
    CERT.write_bytes(cert)
    KEY.write_bytes(key)
SERVER = ssl.PEM_cert_to_DER_cert(CERT.read_text())
for port, talk in ((6466, remote), (6467, pairing)):
    threading.Thread(target=serve, args=(port, talk), daemon=True).start()
say("READY")
time.sleep(float(next((a for a in sys.argv[1:] if a.isdigit()), 3600)))
