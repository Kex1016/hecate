# NixOS VM test for programs.hecate.gaming.decky: no Steam (unfree, and its UI needs a GPU),
# so a stand-in answers on Steam's CEF port and a small plugin with a Python backend checks
# that plugins load and drop to the unprivileged user.
{ self, pkgs }:
let
  # A plugin with a backend: records who it runs as.
  plugin = pkgs.runCommand "decky-test-plugin" { } ''
    mkdir -p $out/dist
    cat > $out/plugin.json <<'EOF'
    {"name": "hecate test", "author": "hecate", "flags": [], "api_version": 1, "publish": {"tags": [], "description": "test", "image": ""}}
    EOF
    cat > $out/package.json <<'EOF'
    {"name": "hecate-test", "version": "0.0.1", "type": "module"}
    EOF
    cat > $out/main.py <<'EOF'
    import os, pwd

    class Plugin:
        async def _main(self):
            path = os.path.join(os.environ["DECKY_PLUGIN_RUNTIME_DIR"], "whoami")
            with open(path, "w") as f:
                f.write(pwd.getpwuid(os.getuid()).pw_name + " " + os.environ["HOME"])

        async def _unload(self):
            pass
    EOF
    echo 'export default function(){}' > $out/dist/index.js
  '';

  # Steam's CEF debugging port, as far as Decky's first request goes: logs what it asks for.
  cefStandIn = pkgs.writers.writePython3 "cef-stand-in" { } ''
    import http.server
    import json


    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            with open("/tmp/cef-requests", "a") as f:
                f.write(self.path + "\n")
            body = json.dumps([]).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(body)


    http.server.HTTPServer(("127.0.0.1", 8080), H).serve_forever()
  '';
in
import ./vm-test.nix pkgs {
  name = "hecate-decky";
  nodes.machine =
    { pkgs, ... }:
    {
      imports = [ self.nixosModules.default ];
      programs.hecate.gaming.decky = {
        enable = true;
        allowedUsers = [ "alice" ];
      };
      users.users.alice = {
        isNormalUser = true;
        uid = 1000;
      };
      users.users.bob.isNormalUser = true;
      # The firewall on nftables, flushing the whole ruleset on every reload (RG2 #12).
      networking.nftables = {
        enable = true;
        flushRuleset = true;
      };
      environment.systemPackages = [ pkgs.curl ];
      systemd.services.cef-stand-in = {
        wantedBy = [ "multi-user.target" ];
        before = [ "decky-loader.service" ];
        serviceConfig.ExecStart = cefStandIn;
      };
    };

  testScript = ''
    machine.wait_for_unit("decky-loader.service")
    machine.wait_until_succeeds("journalctl -u decky-loader | grep -q 'import plugins from'", timeout=300)
    machine.wait_for_open_port(1337)

    with subtest("listens on localhost only"):
        listen = machine.succeed("ss -Htlnp 'sport = :1337'")
        print(listen)
        assert "127.0.0.1:1337" in listen, listen

    with subtest("answers its HTTP API"):
        token = machine.succeed("curl -sf http://127.0.0.1:1337/auth/token").strip()
        assert len(token) > 10, token

    with subtest("only root and allowedUsers reach the ports"):
        machine.succeed("curl -sf http://127.0.0.1:1337/auth/token")
        machine.succeed("su alice -c 'curl -sf http://127.0.0.1:1337/auth/token'")
        machine.succeed("su alice -c 'curl -sf http://127.0.0.1:8080/json'")
        machine.fail("su bob -c 'curl -sf --max-time 5 http://127.0.0.1:1337/auth/token'")
        machine.fail("su bob -c 'curl -sf --max-time 5 http://127.0.0.1:8080/json'")
        machine.fail("su -s /bin/sh decky -c 'curl -sf --max-time 5 http://127.0.0.1:1337/auth/token'")

    with subtest("the restriction survives an nftables reload and restart"):
        for action in ["reload", "restart"]:
            pid = machine.succeed("systemctl show -P MainPID decky-loader").strip()
            machine.succeed(f"systemctl {action} nftables")
            machine.wait_until_succeeds("nft list table inet hecate-decky")
            machine.fail("su bob -c 'curl -sf --max-time 5 http://127.0.0.1:1337/auth/token'")
            machine.succeed("su alice -c 'curl -sf http://127.0.0.1:1337/auth/token'")
            # Decky itself keeps running.
            assert machine.succeed("systemctl show -P MainPID decky-loader").strip() == pid

    with subtest("Decky doesn't start without the restriction"):
        # Starting Decky pulls the restriction in; with its table gone behind systemd's back,
        # Decky refuses to start.
        machine.succeed("nft delete table inet hecate-decky")
        machine.fail("systemctl restart decky-loader")
        machine.succeed("systemctl restart decky-loader-access")
        machine.succeed("systemctl start decky-loader")
        machine.wait_for_open_port(1337)

    with subtest("runs as root, state dir owned by the decky user"):
        machine.succeed("test \"$(systemctl show -P MainPID decky-loader | xargs ps -o user= -p)\" = root")
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader)\" = decky")
        machine.succeed("test -d /var/lib/decky-loader/plugins")

    with subtest("reaches Steam's CEF port"):
        machine.wait_until_succeeds("grep -q '^/json' /tmp/cef-requests", timeout=60)

    with subtest("loads a plugin with a backend, as the decky user"):
        machine.succeed("cp -r ${plugin} /var/lib/decky-loader/plugins/hecate-test")
        machine.succeed("chmod -R u+w /var/lib/decky-loader/plugins/hecate-test")
        machine.succeed("systemctl restart plugin_loader")
        machine.wait_until_succeeds(
            "cat /var/lib/decky-loader/data/hecate-test/whoami | grep -qx 'decky /var/lib/decky-loader'",
            timeout=300,
        )

    with subtest("its updater can't rewrite units"):
        machine.succeed("systemctl show -P Environment decky-loader | grep -q KEEP_SYSTEMD_SERVICE=1")

    with subtest("a restart leaves root-owned plugin files root's"):
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader/plugins/hecate-test/plugin.json)\" = root")
        machine.succeed("touch /var/lib/decky-loader/plugins/hecate-test/root-file")
        # Boot, the refused start above, its start after, and the plugin_loader restart are
        # four starts already: a fast run puts this fifth one inside systemd's start limit
        # (5 in 10 s) and it is refused with start-limit-hit. Not something Decky does.
        machine.succeed("systemctl reset-failed decky-loader")
        machine.succeed("systemctl restart decky-loader")
        machine.wait_for_open_port(1337)
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader/plugins/hecate-test/plugin.json)\" = root")
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader/plugins/hecate-test/root-file)\" = root")
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader/plugins)\" = root")
        machine.succeed("test \"$(stat -c %U /var/lib/decky-loader)\" = decky")

    with subtest("stopping it stops the plugins"):
        machine.succeed("systemctl stop decky-loader")
        machine.fail("pgrep -u decky")

    with subtest("Steam's CEF debugging file for each user at login"):
        machine.succeed("loginctl enable-linger alice")
        machine.wait_for_unit("user@1000.service")
        machine.wait_until_succeeds("test -f /home/alice/.local/share/Steam/.cef-enable-remote-debugging")
        machine.succeed("test \"$(stat -c %U /home/alice/.local/share/Steam/.cef-enable-remote-debugging)\" = alice")
        machine.succeed("test \"$(stat -c %U /home/alice/.local/share/Steam)\" = alice")
  '';
}
