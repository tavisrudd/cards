"""Work packets retain actionable context and enforce a shared output budget."""
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'bin'))
import card_packet as cp

class PacketTests(unittest.TestCase):
    def setUp(self):
        self.tmp=tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root=Path(self.tmp.name)
        self.path=self.root/'notes/C1/index.org'
        self.path.parent.mkdir(parents=True)
        self.path.write_text('''* COMMENT meta
:PROPERTIES:
:ID: bookkeeping
:CLOCK_SESSION_ID: secret
:END:
#+title: C1 — Work
* Context
:PROPERTIES:
:ID: context
:END:
Read [[id:finding][Finding]] and [[https://example.com][Spec]].
* Scope and gate
Keep important acceptance criteria.
* DONE Old task
Old evidence must not leak.
** TODO Stale child
Also omit me.
* TODO First task
First task body.
* STARTED Current task
:PROPERTIES:
:ID: current
:END:
:LOGBOOK:
secret log
:END:
Current task body.
** Notes
Keep nested decisions.
** DONE Old subtask
Skip this evidence.
*** Evidence
Secret old evidence.
* WAITING Next task
Next task body.
''')
        self.target=self.root/'report.org'
        self.target.write_text('* Findings\n** TODO Finding\n:PROPERTIES:\n:ID: finding\n:END:\nFix this important defect.\n*** Evidence\nMore detail.\n** Other\nUnrelated evidence.\n')
        self.data={'id':'C1','todo':'STARTED','title':'Work','path':str(self.path),'state':'active'}
        self.renderer=patch.object(cp,'render',side_effect=lambda text:text)
        self.renderer.start();self.addCleanup(self.renderer.stop)

    def test_id_locators_omit_redundant_path(self):
        section = cp.Section(1, 'Scope', 50, [], 'org:scope')
        self.assertEqual(cp.locator(self.path, section, self.root), '[[id:org:scope][L:50]]')
        section.org_id = None
        self.assertEqual(cp.locator(self.path, section, self.root), '[L:50]')
        section.org_id = 'org:scope'
        section.revision = 'abc1234'
        self.assertEqual(cp.file_header(self.path, self.root, section.revision), '** [[file-rev:abc1234:notes/C1/index.org][C1]]')

    def test_file_headers_use_card_relative_paths(self):
        self.assertEqual(cp.file_header(self.path, self.root), '** [[file:notes/C1/index.org][C1]]')
        self.assertEqual(cp.file_header(self.path.parent / 'report.org', self.root), '** [[file:notes/C1/report.org][C1/report.org]]')
        self.assertEqual(cp.file_header(self.root / 'docs/design.org', self.root), '** [[file:docs/design.org][docs/design.org]]')
        result = cp.work_packet(self.root, [self.data])
        self.assertEqual(result.count('** [[file:notes/C1/index.org][C1]]'), 0)
        self.assertEqual(result.count('** [[file:report.org][report.org]]'), 1)
        self.assertNotIn('notes/C1/index.org:', result)

    def test_rich_file_headings_link_revision_and_fold_children(self):
        self.assertEqual(cp.file_header(self.path, self.root, 'abc1234'),
                         '** [[file-rev:abc1234:notes/C1/index.org][C1]]')
        self.assertEqual(cp.file_header(self.target, self.root),
                         '** [[file:report.org][report.org]]')
        result = cp.work_packet(self.root, [self.data], pretty=True)
        self.assertIn('** [[file:report.org][report.org]]\n*** TODO Finding', result)
        self.assertNotIn('Linked context:', result)

    def test_rich_references_are_actionable_links(self):
        self.path.write_text(self.path.read_text().replace('and [[https://example.com][Spec]]',
            'and [[https://example.com][Spec]] and [[file:../../report.org][Report]]'))
        result = cp.work_packet(self.root, [self.data], expand=False, pretty=True)
        references = result.split('** References:')[1]
        self.assertIn('- [[id:finding][Finding]]', references)
        self.assertIn('- [[https://example.com][Spec]]', references)
        self.assertIn(f'- [[file:{self.target}][Report]]', references)

    def test_heading_locators_preserve_depth(self):
        result = cp.work_packet(self.root, [self.data])
        self.assertIn('** STARTED Current task [[id:current][L:20]]', result)
        self.assertIn('*** Notes [L:28]', result)
        self.assertIn('*** TODO Finding [[id:finding][L:2]]', result)
        self.assertNotIn('** [[file:notes/C1/index.org][C1]]', result)

    def test_return_to_card_emits_file_header(self):
        self.path.write_text(self.path.read_text().replace('and [[https://example.com][Spec]]',
                                                            'and [[id:current][Return]]'))
        result = cp.work_packet(self.root, [self.data])
        self.assertEqual(result.count('** [[file:notes/C1/index.org][C1]]'), 1)
        self.assertLess(result.index('** [[file:report.org][report.org]]'), result.index('** [[file:notes/C1/index.org][C1]]'))
        self.assertNotIn('F:', result.split('** [[file:report.org][report.org]]')[0])

    def test_pinned_link_reads_revision_instead_of_working_copy(self):
        def git(*args):
            return subprocess.run(['git', *args], cwd=self.root, text=True,
                                  capture_output=True, check=True).stdout.strip()
        git('init', '-q')
        git('add', 'report.org')
        git('-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
            '-c', 'core.hooksPath=/dev/null', '-c', 'commit.gpgsign=false',
            'commit', '-qm', 'Fixture')
        revision = git('rev-parse', 'HEAD')
        self.target.write_text('Working copy must not be read.')
        packet = cp.Packet(self.root, 12000, True)
        path, section = packet.resolve(f'file-rev:{revision}:report.org::*TODO Finding', self.path)
        result = packet.excerpt(path, section)
        self.assertIn('Fix this important defect', result)
        self.assertNotIn('Working copy', result)
        self.assertIn('file-rev:' + revision + ':', cp.file_header(path, self.root, section.revision))

    def test_metadata_subtrees_hidden_from_peek_outline(self):
        self.target.write_text('* COMMENT meta\nPrivate bookkeeping.\n** Internal\nHidden body.\n* Visible\nPublic body.\n')
        packet = cp.Packet(self.root, 12000, True)
        path, section = packet.resolve('file:../../report.org', self.path)
        result = packet.excerpt(path, section)
        self.assertIn('* Visible', result)
        self.assertNotIn('COMMENT meta', result)
        self.assertNotIn('Internal', result)
        metadata = packet.read(path)[1]
        self.assertEqual(packet.excerpt(path, metadata), '** omitted\n- Metadata.')

    def test_budget_closes_literal_block(self):
        text = '* Task\n#+begin_src sh\n' + 'echo long line\n' * 100 + '#+end_src\n'
        result = cp.bounded(text, 500, 'expand')
        self.assertLessEqual(len(result), 500)
        self.assertEqual(result.count('#+begin_src'), result.count('#+end_src'))
        self.assertIn('** omitted', result)

    def test_lane_is_included_only_for_multi_lane_project(self):
        self.data['lane'] = 'review'
        for name in ('review', 'build'):
            lane = self.root / 'notes' / name
            (lane / 'active').mkdir(parents=True)
            (lane / 'next').mkdir()
            (lane / 'index.org').write_text('* Lane\n')
            result = cp.work_packet(self.root, [self.data], expand=False)
            expected = ('* C1 | active | Work' if name == 'review'
                        else '* C1 | review | active | Work')
            self.assertEqual(result.splitlines()[0], expected)

    def test_current_task_context_and_linked_finding(self):
        result=cp.work_packet(self.root,[self.data])
        for content in ['Current task body','Keep nested decisions','acceptance criteria','Fix this important defect','id:current','id:finding','https://example.com']:
            self.assertIn(content,result)
        for hidden in ['secret','Old evidence','Secret old','First task body','Next task body','Stale child','Unrelated evidence',':PROPERTIES:']:
            self.assertNotIn(hidden,result)
        self.assertIn('Open tasks:',result)
        self.assertIn('** omitted\n- 2 completed tasks.',result)

    def test_batch_deduplicates_target_and_bounds_total(self):
        other={**self.data,'id':'C2'}
        result=cp.work_packet(self.root,[self.data,other],4000)
        self.assertLessEqual(len(result),4000)
        self.assertEqual(result.count('Fix this important defect'),1)
        self.assertIn('already included above',result)

    def test_no_links_and_budget_truncation(self):
        self.path.write_text(self.path.read_text().replace('Current task body.', 'Current task body.' + 'x'*10000))
        result=cp.work_packet(self.root,[self.data],1000,False)
        self.assertLessEqual(len(result),1000)
        self.assertNotIn('Fix this important defect',result)
        self.assertIn('** omitted',result)
        with self.assertRaises(ValueError):cp.work_packet(self.root,[self.data],10)

    def test_duplicate_id_is_explicit_not_silent(self):
        (self.root/'duplicate.org').write_text('* Duplicate\n:PROPERTIES:\n:ID: finding\n:END:\n')
        result=cp.work_packet(self.root,[self.data])
        self.assertIn('ID has 2 destinations',result)
        self.assertNotIn('Fix this important defect',result)

    def test_missing_link_does_not_lose_card(self):
        self.target.unlink()
        result=cp.work_packet(self.root,[self.data])
        self.assertIn('Current task body',result)
        self.assertIn('ID has 0 destinations',result)

    def test_relative_file_link_and_heading(self):
        packet=cp.Packet(self.root,12000,True)
        path,section=packet.resolve('file:../../report.org::*TODO Finding',self.path)
        self.assertEqual(path,self.target)
        self.assertEqual(section.org_id,'finding')

    def test_literal_blocks_keep_heading_and_drawer_text(self):
        rows=cp.sections('* Task\n#+begin_src org\n* DONE literal\n:LOGBOOK:\nliteral log\n:END:\n#+end_src\n* Next\n')
        self.assertEqual([s.title for s in rows],['','Task','Next'])
        self.assertIn(':LOGBOOK:',rows[1].body)

    def test_plain_linked_excerpts_omit_file_settings_and_keep_literal_keywords(self):
        declaration = '#+TODO: TODO STARTED PAUSED WAITING | DONE CANCELLED'
        self.target.write_text(declaration + '\n#+DATE: 2026-09-30\n#+date: 2026-09-30\n'
                               + '#+begin_src org\n' + declaration + '\n#+end_src\n'
                               + self.target.read_text())
        self.path.write_text(self.path.read_text().replace('Read [[id:finding]',
                             'Read [[file:../../report.org][Report]] and [[id:finding]'))
        for build in (
            lambda pretty: cp.work_packet(self.root, [self.data], pretty=pretty),
            lambda pretty: cp.peek(self.root, ['file:report.org'], self.root / '.source', pretty=pretty),
        ):
            plain = build(False)
            self.assertEqual(plain.count(declaration), 1)
            self.assertIn('#+begin_src org\n' + declaration + '\n#+end_src', plain)
            self.assertNotIn('#+DATE:', plain)
            self.assertNotIn('#+date:', plain)
            self.assertEqual(build(True).count(declaration), 2)

    def test_plain_settings_filter_keeps_content_directives(self):
        source = ('* Context\n  #+seq_todo: TODO | DONE\n#+TYP_TODO: IDEA | DONE\n'
                  '#+OPTIONS: toc:nil\n#+HTML_HEAD: export config\n'
                  '#+CUSTOM_FILE_SETTING: config\n#+NAME: example\n#+CAPTION: Explanation\n'
                  '#+ATTR_HTML: :width 100\n#+RESULTS: example\n#+TBLFM: $2=$1\n')
        body = cp.sections(source)[1].body
        self.assertEqual(body, ['#+NAME: example', '#+CAPTION: Explanation',
                                '#+ATTR_HTML: :width 100', '#+RESULTS: example', '#+TBLFM: $2=$1'])

    def test_org_body_keeps_markup_blocks_and_indentation(self):
        self.renderer.stop()
        text = '  first\n  second\n#+begin_src sh\necho hi\n#+end_src\n| a | b |'
        self.assertEqual(cp.render(text), text)

    def test_whole_file_tree_has_no_phantom_parent(self):
        packet = cp.Packet(self.root, 12000, True)
        path, section = packet.resolve('file:../../report.org', self.path)
        result = packet.excerpt(path, section, 2)
        self.assertIn('** Findings [L:1]', result)
        self.assertNotIn('Tree:', result)
        self.assertIn('*** TODO Finding [[id:finding][L:2]]', result)
        self.assertNotIn('[L:1]\n\n\n', result)

    def test_cli_batches_and_original_json(self):
        import cards
        project=self.root/'project'
        (project/'notes/lane/active').mkdir(parents=True)
        (project/'notes/lane/next').mkdir()
        (project/'notes/lane/index.org').write_text('* Lane\n')
        (project/'notes/lane/sequence.org').write_text('* Sequence\n')
        (project/'AGENTS.md').write_text('Guide\n')
        for card in ('C1','C2'):
            cards.create_card(project,'lane',card,'Packet CLI','origin','test','test-session')
        cli=Path(__file__).resolve().parents[1]/'bin/cards.py'
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'C1','C2','--chars','3000'],text=True,capture_output=True)
        self.assertEqual(run.returncode,0,run.stderr)
        self.assertLessEqual(len(run.stdout),3001)
        self.assertIn('C1',run.stdout);self.assertIn('C2',run.stdout)
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'C1','--json'],text=True,capture_output=True)
        self.assertEqual(run.returncode,0,run.stderr)
        self.assertIn('"org_id"',run.stdout)
        for command in (['status'], ['lanes'], ['next'], ['list', '--limit', '1'], ['route', 'C1']):
            with self.subTest(command=command):
                run=subprocess.run([sys.executable,str(cli),'--root',str(project),*command],
                                   text=True,capture_output=True)
                self.assertEqual(run.returncode,0,run.stderr)
                self.assertTrue(run.stdout.startswith('* '), run.stdout)
                self.assertNotIn('PASS',run.stdout)
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'list','--state','next'],
                           text=True,capture_output=True,check=True)
        self.assertEqual(run.stdout, '* lane :: cards:2\n** next\n- C1 Packet CLI\n- C2 Packet CLI\n')
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'path','C1'],
                           text=True,capture_output=True,check=True)
        self.assertEqual(run.stdout.strip(),str(project/'notes/C1/index.org'))
