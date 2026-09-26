;;; org-preview.el --- Read-only rendering for C-card previews -*- lexical-binding: t; -*-

(require 'org)
(require 'ox-ascii)

(defun c/org-preview-render (file requested-width)
  "Render FILE as compact ASCII without drawers or Babel evaluation."
  (let* ((org-ascii-text-width (max 40 (min 120 requested-width)))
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
      (user-error "Org preview file is not readable"))
    (with-temp-buffer
      (insert-file-contents file)
      (setq default-directory (file-name-directory file))
      (org-mode)
      (goto-char (point-min))
      (while (re-search-forward "^\\* meta[ \t]*$" nil t)
        (replace-match "* meta :noexport:" t t))
      (org-export-as
       'ascii nil nil t
       '(:with-toc nil :with-title nil :with-author nil :with-date nil
         :with-properties nil :with-drawers nil :with-section-numbers nil
         :with-todo-keywords t :with-tags nil)))))

(defun c/org-preview-encoded (encoded-file width)
  "Return a base64 Org preview for ENCODED-FILE at WIDTH columns."
  (let ((file (decode-coding-string (base64-decode-string encoded-file) 'utf-8)))
    (base64-encode-string
     (encode-coding-string (c/org-preview-render file width) 'utf-8) t)))

(defun c/org-preview-cli ()
  "Print a batch Org preview using C_ORG_FILE and C_ORG_WIDTH."
  (princ (c/org-preview-render
          (getenv "C_ORG_FILE")
          (string-to-number (or (getenv "C_ORG_WIDTH") "76")))))

(provide 'org-preview)
;;; org-preview.el ends here
