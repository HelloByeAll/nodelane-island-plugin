"""从插件仓库根目录运行，给独立 LuaJIT VM 设置隔离的 LOCALAPPDATA。"""
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
from qa.run_lua import runtime


def session(script):
    with runtime(sys.argv[1]) as run:
        run('package.path = "plugins/network/?.lua;" .. package.path')
        run('choice = require "choice"')
        run(script)


def check(directory):
    target = Path(directory) / "隔离网卡测试"
    os.environ["LOCALAPPDATA"] = str(target)
    file = target / "Island" / "state" / "network-adapters.tsv"
    session('assert(#choice.load() == 0)')
    session('assert(choice.save({{id="a",name="无线网络"}, {id="b",name="LAN"}}))')
    assert file.is_file()
    session('local v = choice.load(); assert(#v == 2 and v[1].name == "无线网络" and v[2].id == "b")')
    session('assert(choice.save({{id="b",name="有线网络"}}))')
    session('local v = choice.load(); assert(#v == 1 and v[1].name == "有线网络")')
    session('assert(choice.save({}))')
    session('assert(#choice.load() == 0)')
    header = file.read_bytes()
    file.write_bytes(header + b'a\tEthernet\na\tEthernet\n')
    session('assert(#choice.load() == 1)')
    for damaged in [b"unknown", b"a\tpartial", b"a\t\xff\n", b"a\tb\0c\n", b"x" * 262145]:
        file.write_bytes(header + damaged)
        session('assert(#choice.load() == 0)')


if __name__ == "__main__":
    with TemporaryDirectory() as folder:
        check(folder)
    print("PASS isolated choices: fresh VMs, Unicode, replace, reset, duplicates, damaged state")
