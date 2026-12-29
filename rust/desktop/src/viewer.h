#pragma once
#include <QFontDatabase>
#include <QImageReader>

// cxx-qt-lib does not wrap these two QtGui APIs.
inline bool readableImage(const QString &path)
{
    return QImageReader(path).canRead();
}

inline QFont fixedFont()
{
    return QFontDatabase::systemFont(QFontDatabase::FixedFont);
}
