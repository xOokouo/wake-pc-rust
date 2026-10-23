"""Isolated HTTP tests: fake credentials/state, loopback listener, no real PC commands."""
import base64
import http.client
import json
import os
import pathlib
import socket
import subprocess
import tempfile
import time

root = pathlib.Path(__file__).resolve().parents[1]
exe = root / 'target/release/wake-server'
basic = 'Basic ' + base64.b64encode(b'wake:isolated-test-password').decode()
agent = 'Bearer ' + 'a' * 64
shortcut = 'Bearer ' + 'b' * 64

def call(path, auth='', method='GET', payload=None, headers=None, expect=200):
    h = {'Host':'wake.ppapxd784.xyz', 'Authorization':auth}
    h.update(headers or {})
    body = None if payload is None else json.dumps(payload)
    c = http.client.HTTPConnection('127.0.0.1', 18081, timeout=5)
    c.request(method,path,body=body,headers=h)
    r = c.getresponse()
    content = r.read()
    status = r.status
    c.close()
    assert status == expect, (path,status,expect,content[:200])
    try: return json.loads(content)
    except ValueError: return content.decode()

with tempfile.TemporaryDirectory(prefix='wake-security-') as folder:
    d = pathlib.Path(folder)
    receiver = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    receiver.bind(('127.0.0.1', 0))
    receiver.settimeout(7)
    magic = b'\xff' * 6 + bytes.fromhex('001122334455') * 16
    (d/'.env').write_text(f'PC_MAC=00:11:22:33:44:55\nBROADCAST_IP=127.0.0.1\nWOL_PORT={receiver.getsockname()[1]}\n')
    for name,value in [('.web-password','isolated-test-password'),('.agent-key','a'*64),('.api-key','b'*64)]:
        (d/name).write_text(value)
        (d/name).chmod(0o600)
    env = dict(os.environ,WAKE_LISTEN='127.0.0.1:18081')
    p = subprocess.Popen([str(exe),folder],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
    try:
        for _ in range(50):
            try: call('/'); break
            except OSError: time.sleep(.1)
        else: raise RuntimeError('Test server did not start')
        assert 'shutdown-button' in call('/')
        for path in ['/api/browser/status','/api/browser/shutdown','/api/wake','/api/agent/poll']:
            call(path,method='POST' if path != '/api/browser/status' else 'GET',expect=401)
        call('/api/browser/shutdown',shortcut,'POST',expect=401)
        call('/api/agent/poll',shortcut,'POST',{},expect=401)
        call('/api/wake',agent,'POST',expect=401)
        call('/.env',basic,expect=404)
        call('/',headers={'Host':'evil.example'},expect=403)
        call('/api/agent/poll',agent,'POST',[],expect=400)
        status=call('/api/browser/status',basic)
        token=status['action_token']
        good={'Origin':'https://wake.ppapxd784.xyz','Sec-Fetch-Site':'same-origin','X-Wake-Request':'1','X-Wake-Token':token}
        call('/api/browser/shortcut-setup',expect=401)
        call('/api/browser/shortcut-setup',shortcut,expect=401)
        setup=call('/api/browser/shortcut-setup',basic)
        assert setup['authorization']==shortcut and setup['wake_url'].endswith('/api/wake') and setup['status_url'].endswith('/api/status')
        config=call('/api/browser/push-config',basic)
        assert config['supported'] and len(base64.urlsafe_b64decode(config['public_key']+'=='))==65
        call('/api/browser/push-subscribe',basic,'POST',{'subscription':{'endpoint':'https://127.0.0.1/private'}},headers=good,expect=400)
        call('/api/browser/push-subscribe',basic,'POST',{},headers=dict(good,Origin='https://evil.example'),expect=403)
        for name in ('.push-vapid.pem','.push-state.json'):
            assert (d/name).stat().st_mode & 0o077 == 0, 'Push credentials must be private'
        call('/api/browser/wake',basic,'POST',headers={'X-Wake-Request':'1'},expect=403)
        call('/api/browser/wake',basic,'POST',headers=dict(good,Origin='https://evil.example'),expect=403)
        call('/api/browser/wake',basic,'POST',headers=dict(good,**{'Sec-Fetch-Site':'cross-site'}),expect=403)
        call('/api/browser/shutdown',basic,'POST',headers=good,expect=409)
        boot={'boot_id':'isolated-current','boot_time':time.time()-100,'apps':{'clash':True,'proxy':True,'codex':False,'paired':False},'shutdown_supported':True,'reconnect_supported':True}
        assert call('/api/agent/poll',agent,'POST',boot)['launch'] is None
        initial_status=call('/api/browser/status',basic)
        assert initial_status['stage']=='online'
        assert initial_status['pc_uptime_seconds'] >= 99
        assert initial_status['last_successful_wake_at'] is None, 'An ordinary online start is not a successful wake'
        assert initial_status['reconnect_supported'] is True
        call('/api/browser/wake',basic,'POST',headers=good)
        launch=call('/api/agent/poll',agent,'POST',boot)['launch']
        assert launch is not None, 'Online action must not require a reboot'
        call('/api/agent/ack',agent,'POST',{'id':launch['id'],'boot_id':boot['boot_id']})
        boot['apps']['codex']=True
        call('/api/agent/poll',agent,'POST',boot)
        assert call('/api/browser/status',basic)['stage']=='pairing_required'
        boot['apps']['paired']=True
        call('/api/agent/poll',agent,'POST',boot)
        assert call('/api/browser/status',basic)['stage']=='ready'
        assert 'Codex is ready' in call('/api/status',shortcut)['spoken_status']
        call('/api/browser/shutdown',basic,'POST',headers=good,expect=403)
        time.sleep(3.1)
        call('/api/browser/shutdown',basic,'POST',headers=dict(good,**{'X-Wake-Confirm':'shutdown'}))
        shutdown=call('/api/agent/poll',agent,'POST',boot)['shutdown']
        assert shutdown['boot_id']==boot['boot_id'] and shutdown['expires_at']-time.time() <= 60
        # The board may ignore the initial packet while Windows is powering off.
        # Queue immediately, even inside the shutdown action's three-second cooldown.
        call('/api/browser/wake',basic,'POST',headers=good)
        assert receiver.recv(2048) == magic
        queued=call('/api/browser/status',basic)
        assert queued['stage']=='waiting_for_shutdown'
        assert queued['wake_retry']['interval_seconds']==5
        call('/api/wake',shortcut,'POST')
        repeated=call('/api/browser/status',basic)
        assert repeated['request_id']==queued['request_id']
        assert repeated['expires_at']==queued['expires_at'], 'Repeated taps must not extend the authorization'
        old=call('/api/agent/poll',agent,'POST',boot)
        assert old['launch'] is None and old['shutdown'] is not None
        call('/api/agent/shutdown-ack',agent,'POST',dict(shutdown,boot_id='wrong'),expect=409)
        call('/api/agent/shutdown-ack',agent,'POST',shutdown)
        assert call('/api/agent/poll',agent,'POST',boot)['shutdown'] is None
        call('/api/agent/shutdown-ack',agent,'POST',shutdown,expect=409)
        assert call('/api/browser/status',basic)['stage']=='waiting_for_shutdown', 'Shutdown acknowledgement must preserve queued wake'
        assert receiver.recv(2048) == magic, 'Retry must arrive after the ignored first packet'
        assert call('/api/browser/status',basic)['wake_retry']['attempts'] >= 2
        # Restart the phone server: the retry must resume without any browser request.
        p.terminate(); p.wait(timeout=5)
        p = subprocess.Popen([str(exe),folder],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        assert receiver.recv(2048) == magic, 'Durable retry must resume after a service restart'
        resumed=call('/api/browser/status',basic)
        good['X-Wake-Token']=resumed['action_token']
        assert resumed['request_id']==queued['request_id'] and resumed['stage']=='waiting_for_boot'
        assert call('/api/agent/poll',agent,'POST',boot)['launch'] is None
        boot['boot_id']='isolated-next'
        boot['boot_time']=time.time()
        launched=call('/api/agent/poll',agent,'POST',boot)['launch']
        assert launched is not None, 'Only the new boot receives the launch request'
        call('/api/agent/ack',agent,'POST',{'id':launched['id'],'boot_id':boot['boot_id']})
        receiver.settimeout(5.7)
        try:
            receiver.recv(2048)
            raise AssertionError('Wake packets must stop after the new PC boot checks in')
        except socket.timeout:
            pass
        final_status=call('/api/browser/status',basic)
        assert final_status['last_successful_wake_at'] is not None
        assert final_status['pc_uptime_seconds'] >= 0
        assert any(event['type']=='wake_succeeded' and event['boot_id']=='isolated-next' for event in final_status['history'])
        assert any(event['type']=='codex_ready' and event['boot_id']=='isolated-next' for event in final_status['history'])
        call('/api/browser/reconnect',basic,'POST',headers=good)
        reconnect1=call('/api/agent/poll',agent,'POST',boot)['reconnect']
        assert reconnect1 and reconnect1['boot_id']==boot['boot_id'] and reconnect1['acknowledged'] is False
        call('/api/browser/reconnect',basic,'POST',headers=good)
        reconnect2=call('/api/agent/poll',agent,'POST',boot)['reconnect']
        assert reconnect2['id']==reconnect1['id'], 'Browser retries must not create a second live reconnect command'
        # Agent JSON serializers may round the timestamp by a fraction. The
        # stored server deadline, command ID and boot remain authoritative.
        call('/api/agent/reconnect-ack',agent,'POST',dict(reconnect1,expires_at=reconnect1['expires_at']+0.000001))
        call('/api/agent/reconnect-ack',agent,'POST',reconnect1)
        assert call('/api/agent/poll',agent,'POST',boot)['reconnect'] is None
        final_status=call('/api/browser/status',basic)
        assert any(event['type']=='codex_reconnected' for event in final_status['history'])
        # A ready heartbeat must repair a lost launch acknowledgement.
        time.sleep(3.1)
        boot['apps']['codex']=False
        call('/api/agent/poll',agent,'POST',boot)
        call('/api/browser/wake',basic,'POST',headers=good)
        issued=call('/api/agent/poll',agent,'POST',boot)['launch']
        assert issued is not None
        assert call('/api/browser/status',basic)['stage']=='starting_codex'
        boot['apps']['codex']=True
        healed=call('/api/agent/poll',agent,'POST',boot)
        assert healed['launch'] is None, 'Ready heartbeat must settle the issued request without a separate ack'
        healed_status=call('/api/browser/status',basic)
        assert healed_status['stage']=='ready' and healed_status['expires_at'] is None
        assert healed_status['wake_retry'] is None
        for i in range(10):
            call('/api/browser/status','Basic wrong',headers={'CF-Connecting-IP':'198.51.100.123'},expect=401)
        call('/api/browser/status','Basic wrong',headers={'CF-Connecting-IP':'198.51.100.123'},expect=429)
        call('/api/browser/status',basic,headers={'CF-Connecting-IP':'198.51.100.123'},expect=429)
        call('/api/browser/status',basic)
        print('PASS: HTTP security; immediate post-shutdown wake, repeated-packet delivery to loopback, shutdown acknowledgement race, restart recovery, new-boot stop and replay rejection; no real PC wake or shutdown executed')
    finally:
        p.terminate()
        try: p.wait(timeout=5)
        except subprocess.TimeoutExpired: p.kill();p.wait()
        receiver.close()
