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
''' + '\n' * 20)
        self.target=self.root/'report.org'
        self.target.write_text('* Findings\n** TODO Finding\n:PROPERTIES:\n:ID: finding\n:END:\nFix this important defect.\n*** Evidence\nMore detail.\n** Other\nUnrelated evidence.\n')
        self.data={'id':'C1','todo':'STARTED','title':'Work','path':str(self.path),'state':'active'}
        self.real_file_revision = cp.file_revision
        revision = patch.object(cp, 'file_revision', return_value='abc1234')
        revision.start(); self.addCleanup(revision.stop)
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

    def test_short_cards_show_all_bodies_without_link_expansion(self):
        self.path.write_text(self.path.read_text().rstrip() + '\n')
        self.assertLess(len(self.path.read_text().splitlines()), 50)
        result = cp.work_packet(self.root, [self.data])
        self.assertIn('Old evidence must not leak.', result)
        self.assertIn('Next task body.', result)
        self.assertNotIn('secret log', result)
        self.assertNotIn('bookkeeping', result)
        self.assertNotIn('Fix this important defect.', result)
        self.path.write_text(self.path.read_text() + '\n' * (50 - len(self.path.read_text().splitlines())))
        result = cp.work_packet(self.root, [self.data])
        self.assertNotIn('Old evidence must not leak.', result)
        self.assertIn('Fix this important defect.', result)

    def test_packet_provenance_comes_from_construction_and_link_expansion(self):
        documents = set()
        cp.work_packet(self.root, [self.data], pretty=True, source_documents=documents)
        self.assertEqual(documents, {(self.path.resolve(), None), (self.target.resolve(), None)})
        documents.clear()
        cp.work_packet(self.root, [self.data], pretty=True, expand=False, source_documents=documents)
        self.assertEqual(documents, {(self.path.resolve(), None)})
        self.path.write_text(self.path.read_text().replace('id:finding', 'id:missing'))
        documents.clear()
        cp.work_packet(self.root, [self.data], pretty=True, source_documents=documents)
        self.assertEqual(documents, {(self.path.resolve(), None)})

    def test_same_document_excerpts_retain_single_origin(self):
        self.path.write_text(self.path.read_text().replace('id:finding', 'id:current'))
        documents = set()
        cp.work_packet(self.root, [self.data], pretty=True, source_documents=documents)
        self.assertEqual(documents, {(self.path.resolve(), None)})

    def test_peek_tracks_live_and_revision_origins(self):
        documents = set()
        cp.peek(self.root, ['id:finding'], self.path, pretty=True, source_documents=documents)
        self.assertEqual(documents, {(self.target.resolve(), None)})
        historical = cp.Section(1, 'Query', 1, ['Some text'], revision='deadbeef')
        with patch.object(cp.Packet, 'resolve', return_value=(self.target, historical)), \
             patch.object(cp.Packet, 'parents', return_value=[]), \
             patch.object(cp.Packet, 'excerpt', return_value='Some text'):
            documents.clear()
            cp.peek(self.root, ['file-rev:deadbeef:report.org'], self.path,
                    pretty=True, source_documents=documents)
        self.assertEqual(documents, {(self.target.resolve(), 'deadbeef')})

    def test_file_headers_use_card_relative_paths(self):
        self.assertEqual(cp.file_header(self.path, self.root), '** [[file:notes/C1/index.org][C1]]')
        self.assertEqual(cp.file_header(self.path.parent / 'report.org', self.root), '** [[file-rev:abc1234:notes/C1/report.org][C1/report.org]]')
        self.assertEqual(cp.file_header(self.root / 'docs/design.org', self.root), '** [[file-rev:abc1234:docs/design.org][docs/design.org]]')
        result = cp.work_packet(self.root, [self.data])
        self.assertEqual(result.count('** C1'), 0)
        self.assertEqual(result.count('** [[file-rev:abc1234:report.org][report.org]]'), 1)
        self.assertNotIn('notes/C1/index.org:', result)

    def test_file_targets_pin_non_cards_and_leave_uncommitted_files_unlinked(self):
        with patch.object(cp, 'file_revision', return_value=None):
            self.assertIsNone(cp.file_target(self.target, self.root))
            self.assertEqual(cp.file_header(self.target, self.root), '** report.org')
            self.assertEqual(cp.file_target(self.path, self.root), 'file:notes/C1/index.org')
        subprocess.run(['git', 'init', '-q'], cwd=self.root, check=True)
        subprocess.run(['git', 'add', 'report.org'], cwd=self.root, check=True)
        subprocess.run(['git', '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
                        '-c', 'core.hooksPath=/dev/null', '-c', 'commit.gpgsign=false',
                        'commit', '-qm', 'Report fixture'], cwd=self.root, check=True)
        revision = subprocess.check_output(['git', 'rev-parse', '--short', 'HEAD'], cwd=self.root, text=True).strip()
        # Exercise the real revision query despite the work-packet fixture's stub.
        with patch.object(cp, 'file_revision', self.real_file_revision):
            self.assertEqual(cp.file_revision(self.target, self.root), revision)
            self.assertEqual(cp.file_target(self.target, self.root), f'file-rev:{revision}:report.org')

    def test_rich_file_headings_link_revision_and_fold_children(self):
        self.assertEqual(cp.file_header(self.path, self.root, 'abc1234'),
                         '** [[file-rev:abc1234:notes/C1/index.org][C1]]')
        self.assertEqual(cp.file_header(self.target, self.root),
                         '** [[file-rev:abc1234:report.org][report.org]]')
        result = cp.work_packet(self.root, [self.data], pretty=True)
        self.assertIn('** [[file-rev:abc1234:report.org][report.org]]\n*** TODO Finding', result)
        self.assertNotIn('Linked context:', result)

    def test_rich_references_are_actionable_links(self):
        self.path.write_text(self.path.read_text().replace('and [[https://example.com][Spec]]',
            'and [[https://example.com][Spec]] and [[file:../../report.org][Report]]'))
        result = cp.work_packet(self.root, [self.data], expand=False, pretty=True)
        references = result.split('** References:')[1]
        self.assertIn('- [[id:finding][Finding]]', references)
        self.assertIn('- [[https://example.com][Spec]]', references)
        self.assertIn('- [[file-rev:abc1234:report.org][Report]]', references)

    def test_heading_locators_preserve_depth(self):
        result = cp.work_packet(self.root, [self.data], pretty=True)
        self.assertIn('** STARTED Current task [[id:current][L:20]]', result)
        self.assertIn('*** Notes [L:28]', result)
        self.assertIn('*** TODO Finding [[id:finding][L:2]]', result)
        self.assertNotIn('** [[file:notes/C1/index.org][C1]]', result)

    def test_pretty_full_preserves_file_bases_and_literal_examples(self):
        link = '[[file:report.org::#anchor][Report]]'
        literal = '#+begin_src org\n' + link + '\n#+end_src'
        self.path.write_text('* Context\n' + link + '\n** Details\nNested body.\n' + literal)
        result = cp.pretty_full_card(self.data)
        self.assertIn(f'* [[file:{self.path}][C1 - Work:]]', result)
        self.assertIn(f'[[file:{self.path.parent}/report.org::#anchor][Report]]', result)
        self.assertIn('\n\n* Context', result)
        self.assertIn('\n\n** Details', result)
        self.assertIn(literal, result)

    def test_plain_only_card_entry_links_are_compact(self):
        link = '[[file-rev:abc1234:docs/context/input.org::#anchor][Input]]'
        literal = '#+begin_src org\n' + link + '\n#+end_src'
        text = link + '\n[[file:notes/C1/index.org][Card]]\n[[https://example.com][Web]]\n[[id:finding][Finding]]\n' + literal
        compact = cp.plain_links(text)
        self.assertIn(link, compact)
        self.assertIn('\nC1\n', compact)
        self.assertIn('[[https://example.com][Web]]', compact)
        self.assertIn('[[id:finding][Finding]]', compact)
        self.assertIn(literal, compact)
        self.assertEqual(cp.plain_links(compact), compact)
        for short in (False, True):
            self.path.write_text('* Context\n' + text + '\n* Scope and gate\nGate.\n* TODO Work\nTask.\n'
                                 + ('' if short else 'More body.\n' * 60))
            plain = cp.work_packet(self.root, [self.data], expand=False, tokens=1500)
            rich = cp.work_packet(self.root, [self.data], expand=False, tokens=1500, pretty=True)
            self.assertIn(link, plain)
            self.assertIn(literal, plain)
            self.assertIn(link, rich)

    def test_plain_card_entry_matching_preserves_reports_and_other_paths(self):
        for path in ('notes/C123/index.org', '../C123/index.org',
                     '~/src/project/notes/C123/index.org', '/tmp/cards/C123/index.org'):
            for selector in ('', '::#anchor', '::* Scope and gate'):
                for prefix in ('', 'file:', 'file-rev:abc1234:'):
                    target = path + selector
                    self.assertEqual(cp.plain_links(f'[[{prefix}{target}][Card]]'), 'C123')
        self.assertEqual(cp.plain_links('[[../C1041/index.org]]'), 'C1041')
        self.assertEqual(cp.plain_links('[[https://example.com/C123/index.org][Web]]'), '[[https://example.com/C123/index.org][Web]]')
        for path in ('notes/C123/report.org', 'notes/C123/index.org.bak',
                     'notes/XC123/index.org', 'notes/Cabc/index.org',
                     'docs/index.org', 'notes/C123/subdir/index.org'):
            for prefix in ('', 'file:', 'file-rev:abc1234:'):
                link = f'[[{prefix}{path}::#anchor][Useful label]]'
                self.assertEqual(cp.plain_links(link), link)

    def test_local_tokenizer_works_without_network_or_download_helpers(self):
        import hashlib
        import card_tokens
        from unittest.mock import patch
        vocabulary = Path(card_tokens.__file__).parent / 'data/cl100k_base.tiktoken'
        self.assertEqual(hashlib.sha256(vocabulary.read_bytes()).hexdigest(),
                         '223921b76ee99bde995b7ff738513eef100fb51d18c93597a113bcffe865b2a7')
        card_tokens.encoder.cache_clear()
        with patch('socket.socket', side_effect=AssertionError('network forbidden')), \
             patch('tiktoken.get_encoding', side_effect=AssertionError('downloads forbidden')):
            self.assertEqual(card_tokens.count('hello world'), 2)
            self.assertGreater(card_tokens.count('你好 🐈 <|endoftext|>'), 2)

    def test_truncation_consolidates_generated_omissions_per_card(self):
        from card_tokens import count
        self.path.write_text('* Context\nRead [[id:finding][Finding]].\n' + 'Card context.\n' * 90
                             + '* Scope and gate\nGate.\n* DONE Old task\nClosed.\n* TODO Work\nOpen.\n')
        self.target.write_text('* TODO Finding\n:PROPERTIES:\n:ID: finding\n:END:\n'
                               + 'Linked context.\n' * 1000)
        for pretty in (False, True):
            for cap in (250, 1500):
                with self.subTest(pretty=pretty, cap=cap):
                    result = cp.work_packet(self.root, [self.data], tokens=cap, pretty=pretty)
                    self.assertEqual(result.count('** omitted\n'), 1)
                    self.assertEqual(result.count('More context;'), 1)
                    self.assertIn('1 completed task.', result)
                    self.assertIn(f'c 1 --tokens {cap * 2}', result)
                    self.assertLessEqual(count(result + '\n'), cap)
                    self.assertIn('** [[file-rev:abc1234:report.org][report.org]]', result)

    def test_per_card_token_caps_cover_unicode_links_and_block_closures(self):
        from card_tokens import count
        self.path.write_text('* Context\n' + ('Token estimates for 漢字, paths/like/this and UUIDs 01a0ee4a.\n' * 40)
                             + '* Scope and gate\nMust preserve source blocks.\n* TODO Work\n#+begin_src python\n'
                             + ('print("你好 🐈")\n' * 100) + '#+end_src\n')
        for pretty in (False, True):
            with self.subTest(pretty=pretty):
                result = cp.work_packet(self.root, [self.data, {**self.data, 'id': 'C2'}],
                                        tokens=500, pretty=pretty)
                chunks = result.split('\n\n* C2')
                self.assertEqual(len(chunks), 2)
                for chunk in (chunks[0], '* C2' + chunks[1]):
                    self.assertLessEqual(count(chunk + '\n'), 500)
                self.assertIn('* C1', result)
                self.assertIn('* C2', result)
                self.assertIn('--tokens', result)
                self.assertNotIn('--chars', result)
        block = '* Task\n#+begin_src python\n' + 'print("你好")\n' * 200 + '#+end_src\n'
        result = cp.token_bounded(block, 250, 'c 1 --tokens 500')
        self.assertLessEqual(count(result), 250)
        self.assertIn('#+end_src', result)
        result = cp.peek(self.root, ['id:finding'], self.path, tokens=250)
        self.assertLessEqual(count(result + '\n'), 250)

    def test_plain_packets_omit_generated_heading_locators(self):
        for short in (False, True):
            with self.subTest(short=short):
                if short:
                    self.path.write_text('* Context\n:PROPERTIES:\n:ID: context\n:END:\nBody [[id:finding][Finding]].\n* TODO Task\nTask body.\n')
                plain = cp.work_packet(self.root, [self.data])
                rich = cp.work_packet(self.root, [self.data], pretty=True)
                self.assertNotRegex(plain, r'(?m)^\*+ .*\[L:\d+\]')
                self.assertRegex(rich, r'(?m)^\*+ .*\[L:\d+\]')
                self.assertIn('[[id:finding][Finding]]', plain)
                self.assertIn('* C1', plain)

    def test_return_to_card_emits_file_header(self):
        self.path.write_text(self.path.read_text().replace('and [[https://example.com][Spec]]',
                                                            'and [[id:current][Return]]'))
        result = cp.work_packet(self.root, [self.data])
        self.assertEqual(result.count('** C1'), 1)
        self.assertLess(result.index('** [[file-rev:abc1234:report.org][report.org]]'), result.index('** C1'))
        self.assertNotIn('F:', result.split('** [[file-rev:abc1234:report.org][report.org]]')[0])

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
        for content in ['Current task body','Keep nested decisions','acceptance criteria','Fix this important defect','STARTED Current task','id:finding','https://example.com']:
            self.assertIn(content,result)
        for hidden in ['secret','Old evidence','Secret old','First task body','Next task body','Stale child','Unrelated evidence',':PROPERTIES:']:
            self.assertNotIn(hidden,result)
        self.assertIn('Open tasks:',result)
        self.assertIn('** omitted\n- 2 completed tasks.',result)

    def test_new_card_id_prefers_project_file_over_ignored_build_copy(self):
        subprocess.run(['git', 'init', '-q'], cwd=self.root, check=True)
        (self.root / '.gitignore').write_text('target/\n')
        generated = self.root / 'target/copy.org'
        generated.parent.mkdir()
        generated.write_text(self.path.read_text())
        packet = cp.Packet(self.root, 6000, False)
        path, section = packet.resolve('id:current', self.path)
        self.assertEqual(path, self.path)
        self.assertEqual(section.org_id, 'current')
        self.path.write_text(self.path.read_text().replace(':ID: current', ':ID: current\n:CUSTOM_ID: public'))
        generated.write_text(self.path.read_text())
        packet = cp.Packet(self.root, 6000, False)
        self.assertEqual(packet.resolve('#public', self.path)[0], self.path)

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

    def test_peek_accepts_uuid_shorthand_and_custom_ids(self):
        value = '01a0f527-19c5-74d2-917b-e4a6d0b628b6'
        self.target.write_text(self.target.read_text().replace(':ID: finding',
                              ':ID: org:' + value + '\n:CUSTOM_ID: public-finding'))
        packet = cp.Packet(self.root, 12000, False)
        for target in (value, 'org:' + value, 'id:' + value, 'id:org:' + value,
                       'public-finding', '#public-finding', 'custom-id:public-finding',
                       'file:report.org::#public-finding'):
            with self.subTest(target=target):
                result = cp.peek(self.root, [target], self.root / '.source')
                self.assertIn('Fix this important defect.', result)
                self.assertNotIn('Unrelated evidence.', result)
                path, section = packet.resolve(target, self.root / '.source')
                self.assertEqual(path, self.target)
                self.assertEqual(section.custom_id, 'public-finding')

    def test_custom_id_lookup_rejects_ambiguity_and_ignores_literal_properties(self):
        self.target.write_text(self.target.read_text().replace(':ID: finding', ':ID: finding\n:CUSTOM_ID: public'))
        other = self.root / 'other.org'
        other.write_text('* Literal\n#+begin_src org\n:PROPERTIES:\n:CUSTOM_ID: public\n:END:\n#+end_src\n')
        packet = cp.Packet(self.root, 12000, False)
        self.assertEqual(packet.resolve('public', self.path)[0], self.target)
        other.write_text('* Duplicate\n:PROPERTIES:\n:CUSTOM_ID: public\n:END:\n')
        with self.assertRaisesRegex(ValueError, 'CUSTOM_ID has 2 destinations'):
            cp.Packet(self.root, 12000, False).resolve('public', self.path)

    def test_peek_renders_outline_parents_under_containing_file(self):
        self.target.write_text('* Root\n:PROPERTIES:\n:ID: root\n:END:\nUnrelated root body.\n'
                               '** Branch\n:PROPERTIES:\n:ID: branch\n:END:\nUnrelated parent body.\n'
                               '*** Leaf\n:PROPERTIES:\n:ID: leaf\n:END:\nSelected body.\n'
                               '**** Child\nChild body.\n** Sibling\nSibling body.\n')
        result = cp.peek(self.root, ['id:leaf'], self.path)
        self.assertTrue(result.startswith('* [[file-rev:abc1234:report.org][report.org]]\n'))
        self.assertIn('** Root [[id:root][L:1]]\n*** Branch [[id:branch][L:6]]\n'
                      '**** Leaf [[id:leaf][L:11]]', result)
        self.assertIn('Selected body.', result)
        self.assertIn('***** Child [L:16]', result)
        self.assertNotIn('Unrelated', result)
        self.assertNotIn('Sibling', result)

    def test_peek_parent_chain_skips_previous_sibling_branches(self):
        self.target.write_text('* Root\n** Earlier\n*** Old leaf\n** Current\n'
                               '*** Target\n:PROPERTIES:\n:ID: target\n:END:\nBody.\n')
        result = cp.peek(self.root, ['id:target'], self.path)
        self.assertIn('** Root', result)
        self.assertIn('*** Current', result)
        self.assertIn('**** Target', result)
        self.assertNotIn('Earlier', result)
        self.assertNotIn('Old leaf', result)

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
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'C1','C2','--tokens','750'],text=True,capture_output=True)
        self.assertEqual(run.returncode,0,run.stderr)
        from card_tokens import count
        self.assertLessEqual(count(run.stdout), 1502)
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
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'list','--state','todo'],
                           text=True,capture_output=True,check=True)
        self.assertEqual(run.stdout, '* lane :: cards:2\n** todo 2\n- C1 Packet CLI\n- C2 Packet CLI\n')
        run=subprocess.run([sys.executable,str(cli),'--root',str(project),'path','C1'],
                           text=True,capture_output=True,check=True)
        self.assertEqual(run.stdout.strip(),str(project/'notes/C1/index.org'))
