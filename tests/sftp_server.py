"""Loopback-only SFTP fixture. Dummy credentials; never run against user servers.
Requires paramiko in a disposable test-tools directory (not an app dependency).
"""
import argparse
import errno
import hashlib
import base64
import os
import pathlib
import socket
import threading
import time
import paramiko


class Auth(paramiko.ServerInterface):
    def check_auth_password(self, username, password):
        return paramiko.AUTH_SUCCESSFUL if username == "pocket-test" and password == "dummy-test-password" else paramiko.AUTH_FAILED
    def get_allowed_auths(self, username): return "password"
    def check_channel_request(self, kind, channel_id): return paramiko.OPEN_SUCCEEDED if kind == "session" else paramiko.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED
    def check_channel_pty_request(self, *args): return True
    def check_channel_shell_request(self, channel):
        def shell():
            channel.send(b"DUMMY_SHELL_READY\r\n")
            try:
                while channel.recv(4096): channel.send(b"DUMMY_SHELL_ALIVE\r\n")
            except (OSError, EOFError): pass
        threading.Thread(target=shell, daemon=True).start()
        return True


class Files(paramiko.SFTPServerInterface):
    def __init__(self, server, *args, root, **kwargs):
        super().__init__(server, *args, **kwargs)
        self.root = pathlib.Path(root).resolve()
    def path(self, value):
        path = (self.root / value.lstrip("/")).resolve()
        if path != self.root and self.root not in path.parents: raise OSError(errno.EACCES, "outside fixture")
        return path
    def canonicalize(self, path):
        try: return "/" + self.path(path).relative_to(self.root).as_posix().removeprefix(".")
        except OSError: return "/"
    def stat(self, path):
        try: return paramiko.SFTPAttributes.from_stat(self.path(path).stat())
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def lstat(self, path):
        try: return paramiko.SFTPAttributes.from_stat(self.path(path).lstat())
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def list_folder(self, path):
        try:
            result=[]
            for child in self.path(path).iterdir():
                attr=paramiko.SFTPAttributes.from_stat(child.stat()); attr.filename=child.name; result.append(attr)
            return result
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def open(self, path, flags, attr):
        try:
            actual = self.path(path)
            fd=os.open(actual, flags | getattr(os,"O_BINARY",0), attr.st_mode or 0o600)
            stream=os.fdopen(fd,"r+b" if flags & os.O_RDWR else "wb" if flags & os.O_WRONLY else "rb", buffering=0)
            handle=paramiko.SFTPHandle(flags)
            handle.readfile=stream; handle.writefile=stream
            original=handle.write
            def write(offset, data):
                time.sleep(.005)  # Give cancellation/progress assertions a measurable window.
                return original(offset,data)
            handle.write=write
            return handle
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def mkdir(self, path, attr):
        try: self.path(path).mkdir(mode=0o700); return paramiko.SFTP_OK
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def remove(self, path):
        try: self.path(path).unlink(); return paramiko.SFTP_OK
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)
    def rename(self, old, new):
        try:
            target=self.path(new)
            if target.exists(): return paramiko.SFTP_FAILURE
            self.path(old).rename(target); return paramiko.SFTP_OK
        except OSError as error: return paramiko.SFTPServer.convert_errno(error.errno)


def main():
    parser=argparse.ArgumentParser(); parser.add_argument("--root",required=True); parser.add_argument("--port",type=int,default=22222); args=parser.parse_args()
    root=pathlib.Path(args.root).resolve();root.mkdir(parents=True,exist_ok=True)
    key=paramiko.RSAKey.generate(2048)
    fingerprint="SHA256:"+base64.b64encode(hashlib.sha256(key.asbytes()).digest()).decode().rstrip("=")
    (root/"host-key.json").write_text(__import__("json").dumps({"algorithm":"ssh-rsa","fingerprint":fingerprint}),encoding="utf-8")
    server=socket.socket();server.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1);server.bind(("127.0.0.1",args.port));server.listen(10)
    print("SFTP_FIXTURE_READY",flush=True)
    def serve(client):
        transport=paramiko.Transport(client)
        try:
            transport.add_server_key(key);transport.set_subsystem_handler("sftp",paramiko.SFTPServer,Files,root=root)
            transport.start_server(server=Auth())
            while transport.is_active(): time.sleep(.1)
        except (EOFError,OSError,paramiko.SSHException): pass
        finally: transport.close()
    try:
        while True:
            client,_=server.accept();threading.Thread(target=serve,args=(client,),daemon=True).start()
    finally: server.close()

if __name__ == "__main__": main()
