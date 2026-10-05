"""Caller provenance and bounded coordinator window names."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'bin'))
import agent_context as ac
import cards

class ContextTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.args = SimpleNamespace()

    def write(self, relative, records):
        p = self.home / relative
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(''.join(json.dumps(r) + '\n' for r in records))
        return p

    def codex(self, source='vscode'):
        self.write('sessions/2026/09/30/rollout-sid.jsonl', [
            {'type':'session_meta', 'payload':{'id':'sid','source':source}},
            {'type':'turn_context','timestamp':'2026-09-30',
             'payload':{'model':'gpt-6.1-sol','effort':'low'}}])
        return {'CODEX_HOME':str(self.home),'CODEX_SESSION_ID':'sid'}

    def claude(self, child=None):
        relative = 'projects/p/sid.jsonl' if not child else f'projects/p/sid/subagents/agent-{child}.jsonl'
        self.write(relative, [{'type':'assistant','sessionId':'sid',
            'agentId':child,'isSidechain':bool(child),'timestamp':'2026-09-30',
            'message':{'model':'claude-opus-5-5'},'effort':'medium'}])
        return {'CLAUDE_CONFIG_DIR':str(self.home),'CLAUDE_SESSION_ID':'sid',
                'C_AGENT_ID':child or ''}

    def test_codex_coordinator_and_subagent(self):
        ctx = ac.resolve(self.args, self.codex())
        self.assertEqual(ctx.agent,'gpt-6.1-sol-low')
        self.assertTrue(ctx.coordinator)
        self.assertFalse(ac.resolve(self.args,self.codex({'subagent':{'parent_thread_id':'parent'}})).coordinator)

    def test_claude_live_effort_and_child_identity(self):
        env = self.claude()
        env['CLAUDE_EFFORT']='high'
        self.assertEqual(ac.resolve(self.args,env).agent,'opus-5.5-high')
        child = ac.resolve(self.args,self.claude('kid'))
        self.assertEqual(child.session_id,'sid/agent:kid')
        self.assertEqual(child.agent,'opus-5.5-medium')
        self.assertFalse(child.coordinator)

    def test_codex_child_ignores_inherited_claude_context(self):
        env = self.codex()
        env.update(C_HARNESS='claude-code', C_SESSION_ID='parent', C_AGENT_ID='old', CLAUDE_SESSION_ID='parent')
        self.assertEqual(ac.resolve(self.args,env).session_id,'sid')

    def test_explicit_legacy_and_unknown(self):
        ctx=ac.resolve(SimpleNamespace(session_id='observed',agent='custom'),{})
        self.assertEqual(ctx.agent,'custom')
        self.assertEqual(ac.resolve(self.args, {"USER": "tavis"}).agent, "human:tavis")
        with self.assertRaises(ValueError): ac.resolve(SimpleNamespace(session_id='x',agent='a\nb'),{})

    def test_reverse_large_record_and_partial_tail(self):
        p=self.write('log',[{'n':1,'text':'x'*70000},{'n':2}])
        with p.open('a') as f: f.write('{"incomplete":')
        self.assertEqual([r['n'] for r in ac.reverse_records(p)],[2,1])

    def test_missing_current_effort_does_not_guess(self):
        env=self.codex()
        p=next((self.home/'sessions').glob('*/*/*/*'))
        with p.open('a') as f: f.write(json.dumps({'type':'turn_context','payload':{'model':'new'}})+'\n')
        with self.assertRaises(ValueError): ac.resolve(self.args,env)

    def test_hook_scopes_child_and_preserves_tool_fields(self):
        result=ac.claude_hook({'hook_event_name':'PreToolUse','tool_name':'Bash',
            'session_id':'sid','agent_id':'kid','transcript_path':'/p/sid.jsonl',
            'effort':{'level':'medium'},'tool_input':{'command':'c agent','timeout':1000}})
        output=result['hookSpecificOutput']
        self.assertNotIn('permissionDecision',output)
        self.assertEqual(output['updatedInput']['timeout'],1000)
        self.assertIn('/p/sid/subagents/agent-kid.jsonl',output['updatedInput']['command'])
        self.assertIn('unset CODEX_SESSION_ID',output['updatedInput']['command'])

    def test_agent_cli_needs_no_project(self):
        result=subprocess.run([sys.executable,str(Path(cards.__file__)),'agent'],
            cwd=self.home,env=self.codex(),text=True,capture_output=True)
        self.assertEqual(result.returncode,0,result.stderr)
        self.assertEqual(result.stdout,'gpt-6.1-sol-low\n')

    def test_title_and_ranges(self):
        self.assertEqual(cards.expand_card_ids(['C12-C15','C13']),['C12','C13','C14','C15'])
        self.assertEqual(cards.clock_window_title(['C123','C124','C125']),'C123-125')
        self.assertEqual(cards.clock_window_title(['C123','C125','C129','C135']),'C123+3')
        for n in range(1,100):
            name=cards.clock_window_title([f'C{1000+i*2}' for i in range(n)])
            self.assertLessEqual(len(name),10)

    def test_manual_and_subagent_windows_untouched(self):
        ctx=ac.AgentContext('sid','model',coordinator=True)
        with patch.dict(cards.os.environ,{'TMUX':'socket,1,1','TMUX_PANE':'%1'}), patch.object(cards.subprocess,'run',return_value=subprocess.CompletedProcess([],0,'my work\n','')) as run:
            cards.update_clock_window(self.home,ctx)
            self.assertEqual(run.call_count,1)
            ctx.coordinator=False
            cards.update_clock_window(self.home,ctx)
            self.assertEqual(run.call_count,1)

    def test_generated_window_renamed_and_restored(self):
        p=self.home/'notes/C123/index.org';p.parent.mkdir(parents=True)
        p.write_text('* COMMENT meta\n:PROPERTIES:\n:CLOCK_SESSION_ID: sid\n:END:\n')
        calls=[]
        def tmux(command,**kwargs):
            calls.append(command)
            value='codex\n' if command[1]=='display-message' else 'codex\n' if command[1]=='show-options' else ''
            return subprocess.CompletedProcess(command,0,value,'')
        ctx=ac.AgentContext('sid','model',coordinator=True)
        with patch.dict(cards.os.environ,{'TMUX':'socket,1,1','TMUX_PANE':'%1'}), patch.object(cards.subprocess,'run',side_effect=tmux):
            cards.update_clock_window(self.home,ctx)
            self.assertIn(['tmux','rename-window','-t','%1','C123'],calls)
            p.write_text('* COMMENT meta\n:PROPERTIES:\n:END:\n')
            cards.update_clock_window(self.home,ctx)
            self.assertIn(['tmux','rename-window','-t','%1','codex'],calls)

    def test_human_context_is_observed_without_an_agent_session(self):
        import org_edit
        context = ac.resolve(self.args, {'USER': 'tavis'})
        self.assertEqual(context.user, 'tavis')
        self.assertIsNone(context.session_id)
        self.assertIsNone(context.model)
        self.assertIsNone(context.effort)
        self.assertFalse(context.coordinator)
        with patch.dict(ac.os.environ, {'USER': 'tavis'}, clear=True):
            ac.apply(self.args)
        self.assertEqual(self.args.session_id, 'human:tavis')
        self.assertEqual(org_edit.context_text(self.args), ['User: tavis'])
        with patch('agent_context.pwd.getpwuid', return_value=SimpleNamespace(pw_name='local-user')):
            self.assertEqual(ac.resolve(SimpleNamespace(), {}).user, 'local-user')
        for env in ({'USER': 'bad\nidentity'}, {'USER': 'tavis', 'C_HARNESS': 'codex'},
                    {'USER': 'tavis', 'C_AGENT': 'agent'}, {'USER': 'tavis', 'CLAUDECODE': '1'}):
            with self.subTest(env=env), self.assertRaises(ValueError):
                ac.resolve(SimpleNamespace(), env)
