;;; org-preview.el --- Read-only batch rendering for C-card previews -*- lexical-binding: t; -*-

(require 'org)
(require 'ox-ascii)

(defun c/org-preview-cli ()
  "Render C_ORG_FILE as compact ASCII without metadata drawers or evaluation."
  (let* ((file (getenv "C_ORG_FILE"))
         (requested-width (string-to-number (or (getenv "C_ORG_WIDTH") "76")))
         (org-ascii-text-width (max 40 (min 120 requested-width)))
         (org-ascii-links-to-notes nil)
         (org-export-babel-evaluate nil)
         (org-export-with-toc nil)
         (org-export-with-title nil)
         (org-export-with-author nil)
         (org-export-with-date nil)
         (org-export-with-properties nil)
         (org-export-with-drawers nil)
         (org-export-with-section-numbers nil)
         (org-export-with-todo-keywords t))
    (unless (and file (file-readable-p file))
      (user-error "C_ORG_FILE is not readable"))
    (with-temp-buffer
      (insert-file-contents file)
      (setq buffer-file-name file
            default-directory (file-name-directory file))
      (org-mode)
      (goto-char (point-min))
      (while (re-search-forward "^\\* meta[ \t]*$" nil t)
        (replace-match "* meta :noexport:" t t))
      (princ
       (org-export-as
        'ascii nil nil t
        '(:with-toc nil :with-title nil :with-author nil :with-date nil
          :with-properties nil :with-drawers nil :with-section-numbers nil
          :with-todo-keywords t :with-tags nil))))))

(provide 'org-preview)
;;; org-preview.el ends here
