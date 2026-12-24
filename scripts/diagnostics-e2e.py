"""在回环地址运行一次真实网络检测，打印脱敏结果并验证公开权限。

python3 scripts/diagnostics-e2e.py /path/to/monitor-hub /path/to/monitor-agent

会访问已支持的外部平台、公共 DNS、IP 数据源并连接 TCP 25，不发送邮件或通知。
使用独立临时数据库，不读取生产配置。保留临时目录供复核，内含节点凭据及出口 IP。
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
import time


def wait_for(read, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = read()
        if value:
            return value
        time.sleep(0.5)
    raise TimeoutError("等待检测阶段超时 " + read.__name__)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("hub", type=Path)
    parser.add_argument("agent", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("请启用 Python 断言")
    work = Path(tempfile.mkdtemp(prefix="monitor-diagnostics-"))
    print("临时目录", work, flush=True)
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        host = "127.0.0.1:" + str(sock.getsockname()[1])
    base = "http://" + host
    cookie = ""
    children = []
    env = {k: v for k, v in os.environ.items() if not k.startswith("MONITOR_")}

    def call(path, data=None, method=None, public=False, status=200):
        nonlocal cookie
        conn = http.client.HTTPConnection(host, timeout=10)
        headers = {"Content-Type": "application/json", "Origin": base}
        if cookie and not public:
            headers["Cookie"] = cookie
        try:
            body = None if data is None else json.dumps(data)
            conn.request(method or ("GET" if data is None else "POST"), "/api/" + path, body, headers)
            response = conn.getresponse()
            if not public and response.getheader("set-cookie"):
                cookie = response.getheader("set-cookie").split(";")[0]
            assert response.status == status, (path, response.status, status)
            return json.loads(response.read()) if status == 200 else None
        finally:
            conn.close()

    try:
        hub = subprocess.Popen(
            [args.hub.resolve(), "--listen", host, "--site", "https://diagnostics.example.org",
             "--db", "hub.db", "--themes", "themes"],
            cwd=work, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        children.append(hub)
        for line in hub.stdout:
            if "Emergency password:" in line:
                password = line.split("Emergency password:")[1].strip()
                break
        else:
            raise RuntimeError("临时 Hub 启动失败")

        def listening():
            try:
                return call("me", public=True)
            except ConnectionRefusedError:
                return None

        wait_for(listening, 10)
        call("auth/login", {"password": password})
        node = call("nodes", {"name": "Diagnostics QA"})["id"]
        key = str(node)
        path = f"nodes/{node}/diagnostics"
        # Hold automatic checks until the test has configured its manual run.
        initial = call("diagnostics/settings")["config"]
        assert initial["nodes"][key]["media"] and initial["nodes"][key]["quality"]
        initial["nodes"][key] = {}
        call("diagnostics/settings", {"config": initial}, method="PUT")
        token = call(f"nodes/{node}/token")["token"]
        children.append(subprocess.Popen(
            [args.agent.resolve(), "--server", base], cwd=work,
            env={**env, "MONITOR_TOKEN": token}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        ))

        def ready():
            return call("diagnostics")["nodes"][key]["state"] == "ready"

        wait_for(ready, 15)
        call("diagnostics/settings", public=True, status=401)
        call("diagnostics/run", {"ids": [node]}, public=True, status=401)
        call(path, public=True, status=404)
        config = call("diagnostics/settings")["config"]
        home = ["netflix", "youtube"]
        call("themes/default/config", {"networkChecks": {"home": home}}, method="PUT", status=204)
        config.update(retries=0, timeout=10, concurrency=4, dns_check=True, smtp=True,
                      nodes={key: {"media": True, "quality": True, "public_media": True}})
        config = call("diagnostics/settings", {"config": config}, method="PUT")["config"]
        queued = call("diagnostics/run", {"ids": [node]})
        assert queued["queued"] == [node]
        print("检测项目数", len(config["sites"]), flush=True)

        def results():
            report = call(path)
            return report if report.get("quality_at") and report.get("media_at") else None

        report = wait_for(results, 220)
        assert set(report["families"]) == {"4", "6"}
        for family, row in report["families"].items():
            assert set(row["media"]) == set(config["sites"])
            assert set(row["quality"]) == {"smtp", "blacklist"}
            print("IPv" + family)
            for name, sample in row["media"].items():
                print(name, sample["error"] or sample["result"], sample.get("dns") or "")
            for name, sample in row["quality"].items():
                print(name, sample["error"] or sample["result"]["status"])

        public = call(path, public=True)
        assert "changes" not in public and "quality_at" not in public
        assert all("ip" not in f and "quality" not in f for f in public["families"].values())
        summary = call("diagnostics", public=True)["nodes"][key]
        assert all(set(f["media"]) == set(home) for f in summary["families"].values())
        config["nodes"][key].update(public_media=False, public_quality=True, public_history=True)
        call("diagnostics/settings", {"config": config}, method="PUT")
        public = call(path, public=True)
        assert public["changes"] == [] and "media_at" not in public
        assert all("ip" not in f and "media" not in f for f in public["families"].values())
        assert key not in call("diagnostics", public=True)["nodes"]
        with sqlite3.connect(work / "hub.db") as db:
            assert db.execute("SELECT COUNT(*) FROM diagnostic").fetchone()[0] == 1
            assert db.execute("SELECT COUNT(*) FROM diagnostic_change").fetchone()[0] == 0
        print("双栈上报、首次入库、权限及首页摘要检查通过。各平台可用性请按上方实际结果判断。")
    finally:
        for child in reversed(children):
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(8)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()


if __name__ == "__main__":
    main()
