;;; agent-init.el --- Minimal batch Org setup for project agents -*- lexical-binding: t; -*-

(require 'org)
(require 'org-id)

(setq org-id-prefix "org"
      org-id-method 'uuid
      org-id-uuid-program "uuidgen --time-v7"
      org-log-into-drawer "LOGBOOK"
      org-clock-into-drawer "CLOCK"
      make-backup-files nil)

;; util-linux supplies UUIDv7 on Linux.  macOS's uuidgen can still provide a
;; unique Org ID, although it lacks the time-v7 flag.
(unless (and (executable-find "uuidgen")
             (eq 0 (call-process "uuidgen" nil nil nil "--time-v7")))
  (setq org-id-uuid-program "uuidgen"))

(add-to-list 'load-path (expand-file-name "~/.emacs.d/lisp"))

(defun agent/org-stamp-file (file)
  "Add ID and ADDED to each heading in FILE that lacks them, then save.
This is the batch equivalent of the user's heading-insertion hook.  It does
not change TODO states, add clock entries, or replace existing properties."
  (with-current-buffer (find-file-noselect file)
    (unless (derived-mode-p 'org-mode)
      (user-error "Not an Org file: %s" file))
    (let ((count 0))
      (org-map-entries
       (lambda ()
         (unless (org-entry-get nil "ID")
           (org-id-get-create)
           (setq count (1+ count)))
         (unless (org-entry-get nil "ADDED")
           (org-entry-put nil "ADDED"
                          (format-time-string "[%Y-%m-%d %a %H:%M]"))))
       nil 'file)
      (save-buffer)
      (message "stamped %d headings in %s" count file)
      count)))

(defun agent/org--entry-start ()
  "Return the first position after the heading's properties drawer."
  (save-excursion
    (org-back-to-heading t)
    (forward-line 1)
    (when (looking-at-p "^:PROPERTIES:$")
      (unless (re-search-forward "^:END:$" nil t)
        (user-error "Unclosed properties drawer"))
      (forward-line 1))
    (point)))

(defun agent/org--drawer-end (name)
  "Return the beginning of NAME's closing line, creating the drawer if needed."
  (save-excursion
    (let ((start (agent/org--entry-start))
          (limit (save-excursion
                   (org-back-to-heading t)
                   (forward-line 1)
                   (or (and (re-search-forward "^\\*+ " nil t) (match-beginning 0))
                       (point-max)))))
      (goto-char start)
      (unless (re-search-forward (format "^:%s:$" (regexp-quote name)) limit t)
        (goto-char start)
        (insert (format ":%s:\n:END:\n" name))
        (goto-char start)
        (re-search-forward (format "^:%s:$" (regexp-quote name))))
      (unless (re-search-forward "^:END:$" nil t)
        (user-error "Unclosed %s drawer" name))
      (match-beginning 0))))

(defun agent/org--log-event (event context &optional note)
  "Append a dated EVENT with CONTEXT and NOTE to the current heading."
  (let ((context-text (dss/org-agent--context-text context))
        (end (agent/org--drawer-end "LOGBOOK")))
    (goto-char end)
    (insert (format "- %s %s\n" event
                    (format-time-string "[%Y-%m-%d %a %H:%M]")))
    (when (and note (not (string-empty-p note)))
      (when (string-match-p "[\n\r]" note)
        (user-error "Clock note must be one line"))
      (insert "  Note: " note "\n"))
    (dolist (line (split-string context-text "\n"))
      (insert "  " line "\n"))))

(defun agent/org-clock-by-id (file id direction context &optional note)
  "Write a native CLOCK drawer entry for ID, with a provenance LOGBOOK entry.
DIRECTION is `in' or `out'.  No Emacs clock timer is started or persisted.
Clock-out requires the same session ID that opened the clock."
  (with-current-buffer (find-file-noselect file)
    (unless (derived-mode-p 'org-mode) (user-error "Not an Org file"))
    (goto-char (or (org-find-property "ID" id)
                   (user-error "No heading with ID %s" id)))
    (let* ((session (plist-get context :session-id))
           (_validated (dss/org-agent--context-text context))
           (now (current-time))
           (stamp (format-time-string "[%Y-%m-%d %a %H:%M]" now))
           (end (agent/org--drawer-end "CLOCK"))
           (begin (save-excursion
                    (goto-char end)
                    (re-search-backward "^:CLOCK:$" nil t)
                    (forward-line 1)
                    (point)))
           (open nil))
      (save-excursion
        (goto-char begin)
        (while (re-search-forward "^CLOCK: \\(\\[[^]\n]+\\]\\)$" end t)
          (when open (user-error "Multiple open clocks for %s" id))
          (setq open (cons (match-beginning 0) (match-string-no-properties 1)))))
      (pcase direction
        ('in
         (when open (user-error "Clock already open for %s" id))
         (goto-char end)
         (insert "CLOCK: " stamp "\n")
         (org-entry-put nil "CLOCK_SESSION_ID" session)
         (agent/org--log-event "Clock-in" context note))
        ('out
         (unless open (user-error "No open clock for %s" id))
         (unless (equal session (org-entry-get nil "CLOCK_SESSION_ID"))
           (user-error "Clock belongs to another session"))
         (let* ((minutes (max 0 (floor (/ (float-time
                                           (time-subtract now
                                                          (org-time-string-to-time (cdr open))))
                                          60))))
                (duration (format "%d:%02d" (/ minutes 60) (% minutes 60))))
           (goto-char (car open))
           (delete-region (point) (line-end-position))
           (insert (format "CLOCK: %s--%s => %s" (cdr open) stamp duration)))
         (org-entry-delete nil "CLOCK_SESSION_ID")
         (agent/org--log-event "Clock-out" context note))
        (_ (user-error "Unknown clock direction: %s" direction)))
      (save-buffer)
      (message "clock-%s %s" direction id))))

(defun agent/org-card-state-by-id (file id todo context &optional note)
  "Set card TODO_STATE on the metadata heading and log the agent context."
  (with-current-buffer (find-file-noselect file)
    (unless (derived-mode-p 'org-mode) (user-error "Not an Org file"))
    (goto-char (or (org-find-property "ID" id)
                   (user-error "No heading with ID %s" id)))
    (unless (looking-at-p "^\\* COMMENT meta\\(?:[ \t]\\|$\\)")
      (user-error "Card state belongs on * COMMENT meta"))
    (unless (member todo '("TODO" "STARTED" "WAITING" "DONE"))
      (user-error "Invalid card state: %s" todo))
    (let ((old (org-entry-get nil "TODO_STATE")))
      (unless old (user-error "Missing TODO_STATE on card metadata"))
      (dss/org-agent--context-text context)
      (unless (equal old todo)
        (org-entry-put nil "TODO_STATE" todo)
        (agent/org--log-event (format "Card state %s → %s" old todo) context note))
      (save-buffer)
      (message "card state %s → %s" old todo))))

(defun agent/org-cli ()
  "Run a card edit from explicit C_* environment variables."
  (require 'dss-org-agent)
  (let* ((action (getenv "C_ACTION"))
         (file (getenv "C_FILE"))
         (id (getenv "C_ORG_ID"))
         (note (getenv "C_NOTE"))
         (context (list :agent (getenv "C_AGENT")
                        :session-id (getenv "C_SESSION_ID")
                        :turn-id (getenv "C_TURN_ID")
                        :model (getenv "C_MODEL")
                        :effort (getenv "C_EFFORT"))))
    (unless (and file id action) (user-error "Missing C_ACTION, C_FILE or C_ORG_ID"))
    (pcase action
      ("set" (if (with-current-buffer (find-file-noselect file)
                    (goto-char (or (org-find-property "ID" id)
                                   (user-error "No heading with ID %s" id)))
                    (org-entry-get nil "TODO_STATE"))
                 (agent/org-card-state-by-id file id (getenv "C_TODO") context note)
               (dss/org-agent-todo-by-id file id (getenv "C_TODO") context note)))
      ("clock-in" (agent/org-clock-by-id file id 'in context note))
      ("clock-out" (agent/org-clock-by-id file id 'out context note))
      (_ (user-error "Unknown C_ACTION: %s" action)))))

(defun agent/org-stamp-cli ()
  "Stamp the file named in C_FILE for a new Org card."
  (let ((file (getenv "C_FILE")))
    (unless file (user-error "Missing C_FILE"))
    (agent/org-stamp-file file)))

(provide 'agent-init)
;;; agent-init.el ends here
